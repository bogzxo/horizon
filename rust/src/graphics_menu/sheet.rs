//! The sheet: the graphics menu as a module of a game's [`UiCompositor`].
//!
//! Port of the 2D half of `Horizon.UI.Components.GraphicsMenu`. It docks to the right so most of the scene stays in
//! view (a sheet along the bottom on a narrow window), with the presets first, then a section for every group of
//! [`Settings`], a *Running now* section from the facts the host gives, and a footer of Reset defaults, Discard and
//! Apply. Every row shows what was asked for, what is running, and why a row can't be changed.
//!
//! The menu applies nothing itself. Apply takes the staged rows to a [`GraphicsRequest`] list that the host
//! collects with [`GraphicsMenu::take_requests`], carries out (the display through the desktop command queue, the scale
//! into the frame's presentation), then answers with [`GraphicsMenu::report`]: the state the engine really has now, or
//! why it could not. A change of the display is not trusted: the sheet asks *Keep these display settings?* for
//! [`CONFIRM_SECONDS`] and goes back to what ran before when the player says so or does not answer.
//!
//! What the sheet saves, it saves through [`GraphicsMenu::set_saver`]; without one it says changes last until the
//! program ends.

use std::collections::VecDeque;

use glam::Vec2;

use crate::desktop::MonitorInfo;
use crate::input::{GamepadInput, GamepadKind, InputState, Key};
use crate::ui::compositor::{ModuleId, UiCompositor};
use crate::ui::pickers::Selector;
use crate::ui::prelude::{
    Action, Button, Color, Direction, Group, Insets, Label, Layout, Origin, Panel, ScrollPanel,
    Slider, Style, Toggle, Ui, WidgetId,
};
use crate::ui::theme::SurfaceRole;

use super::model::{Fact, Kind, Rejection, Settings, Tone};
use super::rows::{self, GraphicsOptions, GraphicsRequest, GraphicsState};

/// How long a display change waits for the player to keep it, in seconds.
pub const CONFIRM_SECONDS: f32 = 15.0;

const WIDTH: f32 = 440.0;
const NARROW: f32 = 900.0;
const MARGIN: f32 = 16.0;
const PAD: f32 = 16.0;
const NAME_WIDTH: f32 = 160.0;
const CONTROL_WIDTH: f32 = 228.0;
const ROW_HEIGHT: f32 = 32.0;
const NOTE_HEIGHT: f32 = 16.0;
const ROW_SPACING: f32 = 6.0;
const HEADING_HEIGHT: f32 = 30.0;
const SUBTITLE_HEIGHT: f32 = 16.0;
const ISSUE_HEIGHT: f32 = 44.0;
const CONFIRM_HEIGHT: f32 = 64.0;
const SHEET_SPACING: f32 = 8.0;
const FACT_SLOTS: usize = 8;
const HINT_HEIGHT: f32 = 28.0;
const HINT_HOLD_SECONDS: f32 = 8.0;
const HINT_FADE_RATE: f32 = 0.25;
const HINT_MAX_OPACITY: f32 = 0.8;
const HINT_MIN_OPACITY: f32 = 0.35;
const DEFAULT_HINT: &str = "F2  Graphics";

fn hint_width(text: &str) -> f32 {
    (text.chars().count() as f32 * 13.0 * 0.56 + 24.0)
        .ceil()
        .max(64.0)
}

fn hint_opacity_at(age: f32) -> f32 {
    if age < HINT_HOLD_SECONDS {
        HINT_MAX_OPACITY
    } else {
        (HINT_MAX_OPACITY - (age - HINT_HOLD_SECONDS) * HINT_FADE_RATE).max(HINT_MIN_OPACITY)
    }
}

fn hint_panel_color(opacity: f32) -> Color {
    Color::rgba(0.030, 0.034, 0.042, 0.90 * opacity)
}

fn hint_text_color(opacity: f32) -> Color {
    Color::rgba(0.80, 0.83, 0.87, opacity)
}

fn fixed(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        min: Vec2::new(w, h),
        max: Vec2::new(w, if h > 0.0 { h } else { f32::INFINITY }),
        ..Style::default()
    }
}

fn dim() -> Color {
    Color::rgba(0.64, 0.68, 0.73, 1.0)
}

fn bright() -> Color {
    Color::rgba(0.96, 0.97, 0.98, 1.0)
}

fn caution() -> Color {
    Color::rgba(0.98, 0.76, 0.42, 1.0)
}

fn good() -> Color {
    Color::rgba(0.56, 0.87, 0.64, 1.0)
}

fn bad() -> Color {
    Color::rgba(1.0, 0.55, 0.52, 1.0)
}

fn tone_color(tone: Tone) -> Color {
    match tone {
        Tone::Neutral => bright(),
        Tone::Good => good(),
        Tone::Warning => caution(),
        Tone::Error => bad(),
    }
}

/// The buttons of the footer and of the question about a display change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Footer {
    Reset,
    Discard,
    Apply,
    Close,
    Keep,
    GoBack,
}

/// Where the sheet is in an apply.
#[derive(Clone, Debug, PartialEq)]
pub enum ApplyPhase {
    /// Nothing waits on the host.
    Idle,
    /// Requests were taken or are waiting to be; the host has not answered.
    Applying,
    /// The host applied it.
    Applied,
    /// The host could not; the staged values are still staged.
    Rejected(String),
}

#[derive(Clone, Debug)]
struct Row {
    id: String,
    kind: Kind,
    name: WidgetId,
    control: WidgetId,
    note: WidgetId,
    /// Why the last try on this row was refused (a choice that is not there), until it changes.
    refused: Option<String>,
}

#[derive(Clone, Debug)]
struct Confirm {
    /// What ran before the display change, to go back to.
    previous: GraphicsState,
    remaining: f32,
}

/// How tall the rows of the sheet come to, for the scroll panel.
fn content_height(settings: &Settings, facts_shown: usize) -> f32 {
    let mut height = HEADING_HEIGHT + 40.0 + ROW_SPACING;
    if facts_shown > 0 {
        height += HEADING_HEIGHT + facts_shown as f32 * 22.0 + ROW_SPACING;
    }
    for group in settings.groups() {
        height += HEADING_HEIGHT + ROW_SPACING;
        let rows = settings.in_group(group).count() as f32;
        height += rows * (ROW_HEIGHT + NOTE_HEIGHT + ROW_SPACING);
    }
    height + 24.0
}

/// Total vertical space occupied by sheet padding and non-scroll chrome.
fn chrome_height(subtitle_visible: bool, issue_visible: bool, confirm_visible: bool) -> f32 {
    // Base children: header (28), status (18), scroll, footer (40) -> 3 vertical gaps.
    let mut chrome = 2.0 * PAD + 28.0 + 18.0 + 40.0 + 3.0 * SHEET_SPACING;
    if subtitle_visible {
        chrome += SUBTITLE_HEIGHT + SHEET_SPACING;
    }
    if issue_visible {
        chrome += ISSUE_HEIGHT + SHEET_SPACING;
    }
    if confirm_visible {
        chrome += CONFIRM_HEIGHT + SHEET_SPACING;
    }
    chrome
}

/// The widgets of a sheet, made before the menu that owns them.
struct Built {
    sheet: WidgetId,
    title: WidgetId,
    custom_badge: WidgetId,
    subtitle: WidgetId,
    scroll: WidgetId,
    status: WidgetId,
    issue: WidgetId,
    confirm_box: WidgetId,
    confirm_line: WidgetId,
    keep: WidgetId,
    go_back: WidgetId,
    reset: WidgetId,
    discard: WidgetId,
    apply: WidgetId,
    close: WidgetId,
    footer: WidgetId,
    rows: Vec<Row>,
    presets: Vec<(String, WidgetId)>,
    facts: Vec<WidgetId>,
    hint_panel: WidgetId,
    hint_label: WidgetId,
}

/// A graphics menu mounted in a compositor.
pub struct GraphicsMenu {
    module: ModuleId,
    pub(super) settings: Settings,
    running: GraphicsState,
    pub(super) monitors: Vec<MonitorInfo>,
    options: GraphicsOptions,
    title: String,
    subtitle_text: String,
    hint_text: String,
    show_hint: bool,
    hint_age: f32,
    hint_opacity: f32,
    hint_panel: WidgetId,
    hint_label: WidgetId,
    open: bool,
    closing: bool,
    closed: bool,
    rows: Vec<Row>,
    presets: Vec<(String, WidgetId)>,
    sheet: WidgetId,
    title_label: WidgetId,
    custom_badge: WidgetId,
    subtitle_label: WidgetId,
    scroll: WidgetId,
    status: WidgetId,
    issue: WidgetId,
    confirm_box: WidgetId,
    confirm_line: WidgetId,
    keep: WidgetId,
    go_back: WidgetId,
    facts: Vec<WidgetId>,
    facts_shown: usize,
    reset: WidgetId,
    discard: WidgetId,
    apply: WidgetId,
    close: WidgetId,
    footer: WidgetId,
    phase: ApplyPhase,
    in_flight: Option<GraphicsState>,
    requests: VecDeque<GraphicsRequest>,
    confirm: Option<Confirm>,
    saver: Option<Box<dyn FnMut(&GraphicsState, bool) -> Result<(), String>>>,
    recovery_hint: Option<Box<dyn FnMut(&str) -> Option<String>>>,
    launch_pending: bool,
    save_note: Option<Result<(), String>>,
    narrow: Option<bool>,
    layout_size: Option<(u32, u32)>,
    sheet_height: f32,
    chrome_seen: f32,
    seen_version: u64,
    seen_preset_focus: Option<WidgetId>,
    opened: Vec<bool>,
}

impl GraphicsMenu {
    /// The menu of a game that runs `running`, on `monitors`. It is shut until [`open`](Self::open).
    pub fn new(
        compositor: &mut UiCompositor,
        running: GraphicsState,
        monitors: Vec<MonitorInfo>,
        options: GraphicsOptions,
    ) -> Self {
        let settings = rows::build(&running, &monitors, options);
        let module = compositor.create_named("graphics_menu");
        let title = "Graphics".to_owned();
        let built = {
            let host = compositor
                .module_mut(module)
                .expect("the module was just made");
            host.enabled = true;
            host.interactive = false;
            Self::build(&mut host.ui, &settings, &title)
        };
        let mut menu = Self {
            module,
            settings,
            running,
            monitors,
            options,
            title,
            subtitle_text: String::new(),
            hint_text: DEFAULT_HINT.to_owned(),
            show_hint: true,
            hint_age: 0.0,
            hint_opacity: HINT_MAX_OPACITY,
            hint_panel: built.hint_panel,
            hint_label: built.hint_label,
            open: false,
            closing: false,
            closed: false,
            rows: built.rows,
            presets: built.presets,
            sheet: built.sheet,
            title_label: built.title,
            custom_badge: built.custom_badge,
            subtitle_label: built.subtitle,
            scroll: built.scroll,
            status: built.status,
            issue: built.issue,
            confirm_box: built.confirm_box,
            confirm_line: built.confirm_line,
            keep: built.keep,
            go_back: built.go_back,
            facts: built.facts,
            facts_shown: 0,
            reset: built.reset,
            discard: built.discard,
            apply: built.apply,
            close: built.close,
            footer: built.footer,
            phase: ApplyPhase::Idle,
            in_flight: None,
            requests: VecDeque::new(),
            confirm: None,
            saver: None,
            recovery_hint: None,
            launch_pending: false,
            save_note: None,
            narrow: None,
            layout_size: None,
            sheet_height: 160.0,
            chrome_seen: chrome_height(false, false, false),
            seen_version: u64::MAX,
            seen_preset_focus: None,
            opened: Vec::new(),
        };
        menu.layout(compositor, false);
        menu.sync(compositor);
        menu
    }

    // ---- reading -----------------------------------------------------------------------------------------------

    pub fn module(&self) -> ModuleId {
        self.module
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// What the game runs, as last reported.
    pub fn running(&self) -> &GraphicsState {
        &self.running
    }

    /// The state the staged rows ask for.
    pub fn wanted(&self) -> GraphicsState {
        rows::wanted(&self.settings, &self.running, &self.monitors)
    }

    /// What the host said it can do for the display rows.
    pub fn options(&self) -> GraphicsOptions {
        self.options
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn phase(&self) -> &ApplyPhase {
        &self.phase
    }

    /// Whether a display change waits for the player to keep it.
    pub fn is_confirming(&self) -> bool {
        self.confirm.is_some()
    }

    /// Seconds left on the question, `None` when there is none.
    pub fn confirm_remaining(&self) -> Option<f32> {
        self.confirm.as_ref().map(|confirm| confirm.remaining)
    }

    /// Whether the game should leave the keyboard and the pointer alone this frame: the sheet is up, or it shut
    /// during this update and the click or key that shut it was the sheet's.
    pub fn wants_input(&self) -> bool {
        self.open || self.closing || self.closed
    }

    /// Requests are waiting for the host.
    pub fn has_requests(&self) -> bool {
        !self.requests.is_empty()
    }

    /// The widget that edits the setting `id`, for a test or a host that drives the sheet itself.
    pub fn control_of(&self, id: &str) -> Option<WidgetId> {
        self.rows
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.control)
    }

    /// The button of a preset.
    pub fn preset_button(&self, name: &str) -> Option<WidgetId> {
        self.presets
            .iter()
            .find(|(preset, _)| preset.eq_ignore_ascii_case(name))
            .map(|(_, id)| *id)
    }

    /// A footer button, or one of the question about a display change.
    pub fn footer_button(&self, which: Footer) -> WidgetId {
        match which {
            Footer::Reset => self.reset,
            Footer::Discard => self.discard,
            Footer::Apply => self.apply,
            Footer::Close => self.close,
            Footer::Keep => self.keep,
            Footer::GoBack => self.go_back,
        }
    }

    pub fn set_title(&mut self, title: &str) {
        self.title = title.to_owned();
    }

    /// Sets the optional subtitle shown under the title (scene or level name; empty hides it).
    pub fn set_subtitle(&mut self, compositor: &mut UiCompositor, subtitle: &str) {
        if self.subtitle_text == subtitle {
            return;
        }
        self.subtitle_text = subtitle.to_owned();
        if let Some(module) = compositor.module_mut(self.module) {
            let visible = !self.subtitle_text.is_empty();
            module.ui.set_visible(self.subtitle_label, visible);
            if let Some(label) = module.ui.get_mut::<Label>(self.subtitle_label) {
                label.set_text(self.subtitle_text.clone());
            }
        }
        self.sync(compositor);
    }

    /// Where Apply saves what was kept. The saver gets the state that runs after it was applied and kept.
    pub fn set_saver(
        &mut self,
        mut saver: impl FnMut(&GraphicsState) -> Result<(), String> + 'static,
    ) {
        self.launch_pending = false;
        self.saver = Some(Box::new(move |state, _| saver(state)));
    }

    /// Whether the corner graphics hint (`F2  Graphics`) is shown while the sheet is shut.
    pub fn show_hint(&self) -> bool {
        self.show_hint
    }

    /// Shows or hides the corner graphics hint shown while the sheet is shut (matches C#
    /// `GraphicsMenu.ShowHint`). Uses the existing menu module with `interactive = false` when
    /// shut, so no second compositor or duplicate draw/input path is introduced.
    pub fn set_show_hint(&mut self, compositor: &mut UiCompositor, show: bool) {
        if self.show_hint == show {
            return;
        }
        self.show_hint = show;
        if show && !self.open {
            self.hint_age = 0.0;
            self.apply_hint_opacity(compositor, HINT_MAX_OPACITY);
        }
        self.sync_module_state(compositor);
    }

    /// Text of the corner graphics hint shown while the sheet is shut.
    pub fn hint_text(&self) -> &str {
        &self.hint_text
    }

    /// Changes the corner graphics hint text (matches C# `GraphicsMenu.HintText`).
    pub fn set_hint_text(&mut self, compositor: &mut UiCompositor, text: &str) {
        if self.hint_text == text {
            return;
        }
        self.hint_text = text.to_owned();
        let width = hint_width(&self.hint_text);
        if let Some(module) = compositor.module_mut(self.module) {
            module.ui.set_style(
                self.hint_panel,
                Style {
                    size: Vec2::new(width, HINT_HEIGHT),
                    anchor: Origin::BottomLeft,
                    pivot: Some(Origin::BottomLeft),
                    position: Vec2::new(MARGIN, -MARGIN),
                    padding: Insets::new(12.0, 0.0, 12.0, 0.0),
                    layout: Layout::Stack {
                        direction: Direction::Horizontal,
                        spacing: 0.0,
                        stretch: false,
                    },
                    ..Style::default()
                },
            );
            module
                .ui
                .set_style(self.hint_label, fixed((width - 24.0).max(16.0), HINT_HEIGHT));
            if let Some(label) = module.ui.get_mut::<Label>(self.hint_label) {
                label.set_text(self.hint_text.clone());
            }
            module.ui.invalidate();
        }
    }

    fn apply_hint_opacity(&mut self, compositor: &mut UiCompositor, opacity: f32) {
        self.hint_opacity = opacity;
        if let Some(module) = compositor.module_mut(self.module) {
            if let Some(panel) = module.ui.get_mut::<Panel>(self.hint_panel) {
                panel.color = Some(hint_panel_color(opacity));
            }
            if let Some(label) = module.ui.get_mut::<Label>(self.hint_label) {
                label.color = Some(hint_text_color(opacity));
            }
            module.ui.invalidate();
        }
    }

    fn sync_module_state(&self, compositor: &mut UiCompositor) {
        if let Some(module) = compositor.module_mut(self.module) {
            module.enabled = self.open || self.show_hint;
            module.interactive = self.open;
            module.ui.set_visible(self.sheet, self.open);
            module
                .ui
                .set_visible(self.hint_panel, self.show_hint && !self.open);
            module.ui.invalidate();
        }
    }

    /// Optional game-specific recovery guidance shown beneath a rejected apply reason
    /// (matching C# `GraphicsMenu.ApplyRecoveryHint`).
    pub fn set_recovery_hint(&mut self, hint: impl FnMut(&str) -> Option<String> + 'static) {
        self.recovery_hint = Some(Box::new(hint));
    }

    #[cfg(feature = "assets")]
    pub(super) fn set_launch_saver(
        &mut self,
        saver: impl FnMut(&GraphicsState, bool) -> Result<(), String> + 'static,
    ) {
        self.launch_pending = self.settings.has_pending();
        self.saver = Some(Box::new(saver));
    }

    // ---- opening -----------------------------------------------------------------------------------------------

    pub fn open(&mut self, compositor: &mut UiCompositor) {
        self.set_open(compositor, true);
    }

    pub fn close(&mut self, compositor: &mut UiCompositor) {
        self.set_open(compositor, false);
    }

    pub fn toggle(&mut self, compositor: &mut UiCompositor) {
        let open = !self.open;
        self.set_open(compositor, open);
    }

    pub fn set_open(&mut self, compositor: &mut UiCompositor, open: bool) {
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            self.sync(compositor);
            if let Some(first) = self.first_control(compositor)
                && let Some(module) = compositor.module_mut(self.module)
            {
                module.ui.set_focus(Some(first));
            }
        } else {
            if let Some(module) = compositor.module_mut(self.module) {
                module.ui.set_focus(None);
            }
            self.seen_preset_focus = None;
            self.hint_age = 0.0;
            self.apply_hint_opacity(compositor, HINT_MAX_OPACITY);
            self.closing = true;
        }
        self.sync_module_state(compositor);
        self.opened.push(open);
    }

    /// Every change of open or shut since the last call, for a host that keeps something in step with it.
    pub fn take_open_changes(&mut self) -> Vec<bool> {
        std::mem::take(&mut self.opened)
    }

    /// First enabled navigable control in reading order (matching C# `FirstControl`).
    pub fn first_control(&self, compositor: &UiCompositor) -> Option<WidgetId> {
        self.focus_order(compositor).into_iter().next()
    }

    /// Unified input entry point matching C# `GraphicsMenu.HandleInput` + `WalkKeys` + `Walk`:
    /// `F2` or physical gamepad `Start` toggles the sheet; `Escape` or physical gamepad `B` closes
    /// it; while open, arrow keys/`Tab`/`Shift+Tab`/`Enter`/`Space`/`Home` and physical gamepads
    /// navigate and adjust controls in reading order. Keyboard-backed virtual gamepads are ignored.
    pub fn handle_input(&mut self, compositor: &mut UiCompositor, input: &InputState) -> bool {
        let pad_start = input
            .gamepads
            .connected()
            .filter(|pad| pad.kind != GamepadKind::Keyboard)
            .any(|pad| pad.button(GamepadInput::Start).pressed);
        let pad_back = input
            .gamepads
            .connected()
            .filter(|pad| pad.kind != GamepadKind::Keyboard)
            .any(|pad| pad.button(GamepadInput::B).pressed);
        let toggle = input.pressed(Key::F2) || pad_start;
        let dismiss = input.pressed(Key::Escape) || pad_back;
        if self.handle_keys(compositor, toggle, dismiss) {
            return true;
        }
        if !self.open {
            if self.show_hint {
                let pad_wake = input
                    .gamepads
                    .connected()
                    .filter(|pad| pad.kind != GamepadKind::Keyboard)
                    .any(|pad| pad.button(GamepadInput::Back).pressed);
                if input.pressed(Key::F1) || pad_wake {
                    self.hint_age = 0.0;
                    self.apply_hint_opacity(compositor, HINT_MAX_OPACITY);
                }
            }
            return false;
        }
        let mut used = self.handle_keyboard(compositor, input);
        used |= self.handle_gamepad(compositor, input);
        used
    }

    /// Reading-order keyboard navigation on the open sheet (matching C# `GraphicsMenu.WalkKeys`):
    /// `Down`/`Up`/`Tab`/`Shift+Tab` (ignoring `Ctrl+Tab`), `Left`/`Right` to adjust or move
    /// sideways, `Enter`/`KeypadEnter`/`Space` to activate, and `Home` to jump to the first control.
    pub fn handle_keyboard(&mut self, compositor: &mut UiCompositor, input: &InputState) -> bool {
        if !self.open || self.phase == ApplyPhase::Applying {
            return false;
        }
        let mut down = i32::from(input.pressed(Key::Down)) - i32::from(input.pressed(Key::Up));
        if input.pressed(Key::Tab) && !input.modifiers.control {
            down += if input.modifiers.shift { -1 } else { 1 };
        }
        let right = i32::from(input.pressed(Key::Right)) - i32::from(input.pressed(Key::Left));
        let activate = input.pressed(Key::Enter)
            || input.pressed(Key::KeypadEnter)
            || input.pressed(Key::Space);
        let home = input.pressed(Key::Home);

        let mut used = false;
        if home
            && let Some(first) = self.first_control(compositor)
            && let Some(module) = compositor.module_mut(self.module)
        {
            module.ui.set_focus(Some(first));
            if let Some(scroll) = module.ui.get_mut::<ScrollPanel>(self.scroll) {
                scroll.scroll_to_top(false);
            }
            used = true;
        }
        if down != 0 {
            self.move_focus(compositor, down);
            used = true;
        }
        if right != 0 {
            self.adjust_focused(compositor, right);
            used = true;
        }
        if activate
            && let Some(focused) = compositor.module(self.module).and_then(|m| m.ui.focused())
        {
            self.activate_focused(compositor, focused);
            used = true;
        }
        if used {
            self.sync(compositor);
        }
        used
    }

    /// Handles physical gamepad input on the open sheet (`DPad`/`LeftStick` navigation and
    /// adjustment, `A` activate, `B` close, `LB`/`RB` preset cycling). Keyboard-backed virtual
    /// gamepads are ignored so a keyboard read as a pad never steps or presses twice.
    pub fn handle_gamepad(&mut self, compositor: &mut UiCompositor, input: &InputState) -> bool {
        if !self.open {
            if self.show_hint {
                let pad_wake = input
                    .gamepads
                    .connected()
                    .filter(|pad| pad.kind != GamepadKind::Keyboard)
                    .any(|pad| pad.button(GamepadInput::Back).pressed);
                if pad_wake {
                    self.hint_age = 0.0;
                    self.apply_hint_opacity(compositor, HINT_MAX_OPACITY);
                }
            }
            return false;
        }
        let Some(pad) = input
            .gamepads
            .connected()
            .find(|pad| pad.kind != GamepadKind::Keyboard)
        else {
            return false;
        };

        if pad.button(GamepadInput::B).pressed {
            self.close(compositor);
            return true;
        }

        if self.phase == ApplyPhase::Applying {
            return false;
        }

        let down = i32::from(
            pad.button(GamepadInput::DPadDown).pressed
                || pad.button(GamepadInput::LeftStickDown).pressed,
        ) - i32::from(
            pad.button(GamepadInput::DPadUp).pressed
                || pad.button(GamepadInput::LeftStickUp).pressed,
        );
        let right = i32::from(
            pad.button(GamepadInput::DPadRight).pressed
                || pad.button(GamepadInput::LeftStickRight).pressed,
        ) - i32::from(
            pad.button(GamepadInput::DPadLeft).pressed
                || pad.button(GamepadInput::LeftStickLeft).pressed,
        );
        let activate = pad.button(GamepadInput::A).pressed;
        let preset_step = i32::from(pad.button(GamepadInput::RightBumper).pressed)
            - i32::from(pad.button(GamepadInput::LeftBumper).pressed);

        let mut used = false;
        if down != 0 {
            self.move_focus(compositor, down);
            used = true;
        }
        if right != 0 {
            self.adjust_focused(compositor, right);
            used = true;
        }
        if activate
            && let Some(focused) = compositor
                .module(self.module)
                .and_then(|m| m.ui.focused())
        {
            self.activate_focused(compositor, focused);
            used = true;
        }
        if preset_step != 0 && self.confirm.is_none() && !self.presets.is_empty() {
            let len = self.presets.len() as isize;
            let current = self
                .settings
                .active_preset()
                .and_then(|active| self.presets.iter().position(|(name, _)| *name == active.name))
                .or_else(|| {
                    let focused = compositor.module(self.module)?.ui.focused()?;
                    self.presets.iter().position(|(_, id)| *id == focused)
                })
                .map(|idx| idx as isize)
                .unwrap_or(if preset_step > 0 { -1 } else { 0 });
            let next = (current + preset_step as isize).rem_euclid(len) as usize;
            let (name, button_id) = self.presets[next].clone();
            self.stage_preset(&name);
            if let Some(module) = compositor.module_mut(self.module) {
                module.ui.set_focus(Some(button_id));
            }
            self.seen_preset_focus = Some(button_id);
            used = true;
        }
        if used {
            self.sync(compositor);
        }
        used
    }

    fn focus_order(&self, compositor: &UiCompositor) -> Vec<WidgetId> {
        let Some(module) = compositor.module(self.module) else {
            return Vec::new();
        };
        let ui = &module.ui;
        let mut order = Vec::new();
        if self.confirm.is_some() {
            for id in [self.keep, self.go_back] {
                if ui.is_enabled(id) {
                    order.push(id);
                }
            }
            return order;
        }
        for (_, id) in &self.presets {
            if ui.is_enabled(*id) {
                order.push(*id);
            }
        }
        for row in &self.rows {
            if ui.is_enabled(row.control) {
                order.push(row.control);
            }
        }
        for id in [self.reset, self.discard, self.apply, self.close] {
            if ui.is_enabled(id) {
                order.push(id);
            }
        }
        order
    }

    fn move_focus(&mut self, compositor: &mut UiCompositor, delta: i32) {
        let order = self.focus_order(compositor);
        if order.is_empty() {
            return;
        }
        let current = compositor
            .module(self.module)
            .and_then(|m| m.ui.focused())
            .and_then(|id| order.iter().position(|&item| item == id));
        let len = order.len() as isize;
        let next = match current {
            Some(at) => (at as isize + delta.signum() as isize).rem_euclid(len) as usize,
            None if delta > 0 => 0,
            None => order.len() - 1,
        };
        let target = order[next];
        let row_index = self.rows.iter().position(|r| r.control == target);
        if let Some(module) = compositor.module_mut(self.module) {
            module.ui.set_focus(Some(target));
            if let (Some(row_idx), Some(scroll_bounds)) =
                (row_index, module.ui.bounds(self.scroll))
                && let Some(ctrl_bounds) = module.ui.bounds(target)
                && let Some(scroll) = module.ui.get_mut::<ScrollPanel>(self.scroll)
            {
                let top = (ctrl_bounds.y - scroll_bounds.y).max(0.0);
                let bottom = top + ROW_HEIGHT + NOTE_HEIGHT;
                let _ = row_idx;
                scroll.scroll_into_view(top, bottom, false);
            }
        }
    }

    fn adjust_focused(&mut self, compositor: &mut UiCompositor, direction: i32) {
        let Some(focused) = compositor
            .module(self.module)
            .and_then(|m| m.ui.focused())
        else {
            return;
        };
        if let Some(at) = self.rows.iter().position(|row| row.control == focused) {
            let id = self.rows[at].id.clone();
            let kind = self.rows[at].kind;
            let before = self.settings.get(&id).map(|s| s.requested());
            self.rows[at].refused = None;
            let changed = match kind {
                Kind::Toggle | Kind::Choice | Kind::Range => self.settings.nudge(&id, direction),
            };
            if changed && self.settings.get(&id).map(|s| s.requested()) != before {
                if matches!(self.phase, ApplyPhase::Rejected(_)) {
                    self.phase = ApplyPhase::Idle;
                }
                self.settings.clear_preset_rejection();
                self.rows_reconcile();
            }
            return;
        }
        // Horizontal move along presets or footer buttons.
        let line: Vec<WidgetId> = if self.confirm.is_some() {
            vec![self.keep, self.go_back]
        } else if self.presets.iter().any(|(_, id)| *id == focused) {
            self.presets.iter().map(|(_, id)| *id).collect()
        } else if [self.reset, self.discard, self.apply, self.close].contains(&focused) {
            vec![self.reset, self.discard, self.apply, self.close]
        } else {
            return;
        };
        let Some(at) = line.iter().position(|&id| id == focused) else {
            return;
        };
        let Some(module) = compositor.module_mut(self.module) else {
            return;
        };
        let step = direction.signum();
        let mut next = at as isize + step as isize;
        while next >= 0 && (next as usize) < line.len() {
            let candidate = line[next as usize];
            if module.ui.is_enabled(candidate) {
                module.ui.set_focus(Some(candidate));
                break;
            }
            next += step as isize;
        }
    }

    fn activate_focused(&mut self, compositor: &mut UiCompositor, focused: WidgetId) {
        if let Some(at) = self.rows.iter().position(|row| row.control == focused)
            && self.rows[at].kind == Kind::Toggle
        {
            let id = self.rows[at].id.clone();
            let next = f32::from(u8::from(
                !self.settings.get(&id).is_some_and(super::model::Setting::is_on),
            ));
            self.edit(&id, at, next);
            return;
        }
        self.press(compositor, focused);
    }

    fn stage_preset(&mut self, name: &str) {
        for row in &mut self.rows {
            row.refused = None;
        }
        if let Ok(skipped) = self.settings.apply_preset(name) {
            if !skipped.is_empty() {
                self.phase = ApplyPhase::Rejected(
                    self.settings
                        .preset_rejection()
                        .unwrap_or("The preset could not be staged.")
                        .to_owned(),
                );
            } else {
                self.settings.clear_preset_rejection();
                if matches!(self.phase, ApplyPhase::Rejected(_)) {
                    self.phase = ApplyPhase::Idle;
                }
            }
        }
        self.rows_reconcile();
    }

    /// The usual keys: the toggle key opens and shuts, the dismiss key shuts. `true` when the sheet used them.
    pub fn handle_keys(
        &mut self,
        compositor: &mut UiCompositor,
        toggle: bool,
        dismiss: bool,
    ) -> bool {
        if toggle {
            self.toggle(compositor);
            return true;
        }
        if dismiss && self.open {
            self.close(compositor);
            return true;
        }
        false
    }

    // ---- the host's side of an apply ----------------------------------------------------------------------------

    /// The requests Apply made, for the host to carry out in order. Answer with [`report`](Self::report).
    pub fn take_requests(&mut self) -> Vec<GraphicsRequest> {
        self.requests.drain(..).collect()
    }

    /// The host's answer to what [`take_requests`](Self::take_requests) gave. `Ok` carries the state the engine has
    /// now, read back from it: what the player asked for or, where the engine could not do exactly that (exclusive
    /// fullscreen fell back to borderless), what it did. `Err` says why nothing was applied, and what was staged stays
    /// staged to edit or discard.
    pub fn report(&mut self, compositor: &mut UiCompositor, result: Result<GraphicsState, String>) {
        let in_flight = self.in_flight.take();
        let reverting =
            self.confirm.is_none() && self.phase == ApplyPhase::Applying && in_flight.is_none();
        match result {
            Err(reason) => {
                self.launch_pending = false;
                if reverting {
                    // Going back failed too: there is nothing more to do than say so.
                    self.phase = ApplyPhase::Rejected(format!("Could not go back: {reason}"));
                } else {
                    self.phase = ApplyPhase::Rejected(reason);
                }
            }
            Ok(actual) => {
                let previous = std::mem::replace(&mut self.running, actual.clone());
                let display_changed =
                    previous.display != actual.display || previous.monitor != actual.monitor;
                self.settings.commit(None);
                rows::sync_running(&mut self.settings, &actual, &self.monitors);
                self.phase = ApplyPhase::Applied;
                if reverting {
                    self.save_note = None;
                } else if display_changed && self.confirm.is_none() {
                    self.confirm = Some(Confirm {
                        previous,
                        remaining: CONFIRM_SECONDS,
                    });
                    self.save_note = None;
                } else {
                    self.keep_applied();
                }
            }
        }
        self.sync(compositor);
    }

    /// Tells the menu the monitors changed (one was plugged in) without rebuilding rows or moving focus/scroll.
    pub fn set_monitors(&mut self, compositor: &mut UiCompositor, monitors: Vec<MonitorInfo>) {
        if self.monitors == monitors {
            return;
        }
        self.monitors = monitors;
        let running = self.running.clone();
        rows::refresh_capabilities(&mut self.settings, &self.monitors, self.options, &running);
        self.sync(compositor);
    }

    /// Updates runtime display capabilities without rebuilding rows or moving focus/scroll.
    pub fn set_options(&mut self, compositor: &mut UiCompositor, options: GraphicsOptions) {
        if self.options == options {
            return;
        }
        self.options = options;
        let running = self.running.clone();
        rows::refresh_capabilities(&mut self.settings, &self.monitors, self.options, &running);
        self.sync(compositor);
    }

    /// Returns the preset whose button currently has keyboard/gamepad focus, without staging it.
    pub fn preview_preset(&self, compositor: &UiCompositor) -> Option<&super::model::Preset> {
        let focused = compositor.module(self.module)?.ui.focused()?;
        let (name, _) = self.presets.iter().find(|(_, id)| *id == focused)?;
        self.settings
            .presets()
            .iter()
            .find(|preset| preset.name == *name)
    }

    /// Replaces the *Running now* lines.
    pub fn set_facts(&mut self, compositor: &mut UiCompositor, facts: &[Fact]) {
        let Some(module) = compositor.module_mut(self.module) else {
            return;
        };
        let ui = &mut module.ui;
        for (slot, id) in self.facts.iter().enumerate() {
            let fact = facts.get(slot);
            ui.set_visible(*id, fact.is_some());
            if let (Some(fact), Some(label)) = (fact, ui.get_mut::<Label>(*id)) {
                label.set_text(format!("{}   {}", fact.label, fact.value));
                label.color = Some(tone_color(fact.tone));
            }
        }
        let shown = facts.len().min(self.facts.len());
        if shown != self.facts_shown {
            self.facts_shown = shown;
            let height = content_height(&self.settings, shown);
            if let Some(scroll) = ui.get_mut::<ScrollPanel>(self.scroll) {
                scroll.set_content_height(height);
            }
        }
        ui.invalidate();
    }

    fn keep_applied(&mut self) {
        self.confirm = None;
        let startup = std::mem::take(&mut self.launch_pending);
        self.save_note = self.saver.as_mut().map(|save| save(&self.running, startup));
    }

    // ---- input ---------------------------------------------------------------------------------------------------

    /// Carries out what the player did on the sheet: the `(module, widget, action)` triples of
    /// `UiCompositor::drain_actions`. Triples of other modules are left alone. Returns how many were the sheet's.
    pub fn handle_actions(
        &mut self,
        compositor: &mut UiCompositor,
        actions: &[(ModuleId, WidgetId, Action)],
    ) -> usize {
        let mut handled = 0;
        for (module, widget, action) in actions {
            if *module != self.module {
                continue;
            }
            handled += 1;
            self.act(compositor, *widget, action);
        }
        if handled > 0 {
            self.sync(compositor);
        }
        handled
    }

    fn act(&mut self, compositor: &mut UiCompositor, widget: WidgetId, action: &Action) {
        if matches!(action, Action::Pressed) {
            self.press(compositor, widget);
            return;
        }
        let Some(at) = self.rows.iter().position(|row| row.control == widget) else {
            return;
        };
        let (id, kind) = (self.rows[at].id.clone(), self.rows[at].kind);
        let value = {
            let Some(module) = compositor.module_mut(self.module) else {
                return;
            };
            match (kind, action) {
                (Kind::Choice, Action::Selected(index)) => Some(*index as f32),
                (Kind::Toggle, Action::Changed) => module
                    .ui
                    .get::<Toggle>(widget)
                    .map(|toggle| f32::from(u8::from(toggle.on))),
                (Kind::Range, Action::Changed) => {
                    module.ui.get::<Slider>(widget).map(|slider| slider.value)
                }
                _ => None,
            }
        };
        let Some(value) = value else { return };
        self.edit(&id, at, value);
    }

    fn edit(&mut self, id: &str, row: usize, value: f32) {
        self.rows[row].refused = None;
        let before = self.settings.get(id).map(|s| s.requested());
        match self.settings.stage(id, value) {
            Ok(()) => {}
            Err(Rejection::Choice { choice, reason, .. }) => {
                // Step past unavailable choices in the same direction (matching C# GraphicsMenu.Chose).
                let direction = self.settings.get(id).map_or(1, |setting| {
                    let count = setting.choices.len().max(1) as i32;
                    let target = value.round().clamp(0.0, (count - 1) as f32) as i32;
                    let current = setting.requested_index() as i32;
                    let forward = ((target - current) % count + count) % count;
                    if forward <= count / 2 { 1 } else { -1 }
                });
                let moved = self.settings.nudge(id, direction);
                let now = self
                    .settings
                    .get(id)
                    .map(super::model::Setting::requested_text)
                    .unwrap_or_default();
                self.rows[row].refused = Some(format!(
                    "{choice} is unavailable. {reason} {} {now}.",
                    if moved { "Selected" } else { "Kept" }
                ));
            }
            Err(rejection) => self.rows[row].refused = Some(rejection.to_string()),
        }
        if self.settings.get(id).map(|s| s.requested()) != before {
            // Editing after a refusal is the answer to it.
            if matches!(self.phase, ApplyPhase::Rejected(_)) {
                self.phase = ApplyPhase::Idle;
            }
            self.settings.clear_preset_rejection();
            self.rows_reconcile();
        }
    }

    fn rows_reconcile(&mut self) {
        let running = self.running.clone();
        rows::reconcile(&mut self.settings, &self.monitors, &running);
    }

    fn press(&mut self, compositor: &mut UiCompositor, widget: WidgetId) {
        if widget == self.close {
            self.set_open(compositor, false);
        } else if widget == self.reset {
            if self.confirm.is_none() {
                for row in &mut self.rows {
                    row.refused = None;
                }
                let failed = self.settings.reset_to_defaults();
                self.settings.clear_preset_rejection();
                if let Some(first) = failed.first() {
                    self.phase = ApplyPhase::Rejected(first.to_string());
                } else if matches!(self.phase, ApplyPhase::Rejected(_)) {
                    self.phase = ApplyPhase::Idle;
                }
                self.rows_reconcile();
            }
        } else if widget == self.discard {
            if self.confirm.is_none() && self.phase != ApplyPhase::Applying {
                self.launch_pending = false;
                self.settings.revert();
                self.settings.clear_preset_rejection();
                self.phase = ApplyPhase::Idle;
                for row in &mut self.rows {
                    row.refused = None;
                }
                self.rows_reconcile();
            }
        } else if widget == self.apply {
            self.apply_staged();
        } else if widget == self.keep {
            if self.confirm.is_some() {
                self.keep_applied();
            }
        } else if widget == self.go_back {
            self.go_back_now();
        } else if let Some((name, _)) = self.presets.iter().find(|(_, id)| *id == widget).cloned() {
            if self.confirm.is_none() && self.phase != ApplyPhase::Applying {
                self.stage_preset(&name);
            }
        }
    }

    /// Apply: the staged rows become requests. Nothing is applied here.
    pub fn apply_staged(&mut self) {
        if !self.settings.has_pending()
            || self.confirm.is_some()
            || self.phase == ApplyPhase::Applying
        {
            return;
        }
        let wanted = self.wanted();
        let requests = rows::requests(&self.running, &wanted);
        if requests.is_empty() {
            // Staged rows that ask for nothing different (a scale that the Native policy ignores): they are what
            // runs, as far as the engine is concerned.
            self.settings.commit(None);
            self.phase = ApplyPhase::Applied;
            let startup = std::mem::take(&mut self.launch_pending);
            self.save_note = self.saver.as_mut().map(|save| save(&self.running, startup));
            return;
        }
        self.requests.extend(requests);
        self.in_flight = Some(wanted);
        self.phase = ApplyPhase::Applying;
    }

    /// The player said no, or did not answer: the game goes back to what ran before.
    pub fn go_back_now(&mut self) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        self.launch_pending = false;
        let back = rows::requests(&self.running, &confirm.previous);
        self.in_flight = None;
        self.phase = ApplyPhase::Applying;
        self.save_note = None;
        if back.is_empty() {
            self.phase = ApplyPhase::Applied;
        } else {
            self.requests.extend(back);
        }
    }

    /// Time passes: the question about a display change counts down, and the sheet follows the window's shape.
    pub fn update(&mut self, compositor: &mut UiCompositor, dt: f32) {
        let mut dirty = false;
        if let Some(confirm) = &mut self.confirm {
            confirm.remaining -= dt.max(0.0);
            if confirm.remaining <= 0.0 {
                self.go_back_now();
            }
            dirty = true;
        }
        if self.open {
            let screen = compositor.screen();
            let narrow = screen.width < NARROW;
            let size = (
                screen.width.round().max(0.0) as u32,
                screen.height.round().max(0.0) as u32,
            );
            if self.narrow != Some(narrow) || self.layout_size != Some(size) {
                self.layout(compositor, narrow);
                dirty = true;
            }
        }
        if self.settings.version() != self.seen_version {
            dirty = true;
        }
        let preset_focus = compositor
            .module(self.module)
            .and_then(|m| m.ui.focused())
            .filter(|focused| self.presets.iter().any(|(_, id)| *id == *focused));
        if preset_focus != self.seen_preset_focus {
            self.seen_preset_focus = preset_focus;
            dirty = true;
        }
        if !self.open && self.show_hint {
            self.hint_age += dt.max(0.0);
            let opacity = hint_opacity_at(self.hint_age);
            if (opacity - self.hint_opacity).abs() > 0.005 {
                self.apply_hint_opacity(compositor, opacity);
            }
        }
        if dirty {
            self.sync(compositor);
        }
        self.closed = self.closing;
        self.closing = false;
    }

    // ---- the widgets ---------------------------------------------------------------------------------------------

    fn layout(&mut self, compositor: &mut UiCompositor, narrow: bool) {
        self.narrow = Some(narrow);
        let screen = compositor.screen();
        self.layout_size = Some((
            screen.width.round().max(0.0) as u32,
            screen.height.round().max(0.0) as u32,
        ));
        let Some(module) = compositor.module_mut(self.module) else {
            return;
        };
        let (width, height) = if narrow {
            (
                (screen.width - 2.0 * MARGIN).max(200.0),
                (screen.height * 0.62).max(160.0),
            )
        } else {
            (WIDTH, (screen.height - 2.0 * MARGIN).max(160.0))
        };
        module.ui.set_style(
            self.sheet,
            Style {
                size: Vec2::new(width, height),
                anchor: if narrow {
                    Origin::Bottom
                } else {
                    Origin::Right
                },
                pivot: Some(if narrow {
                    Origin::Bottom
                } else {
                    Origin::Right
                }),
                position: if narrow {
                    Vec2::new(0.0, -MARGIN)
                } else {
                    Vec2::new(-MARGIN, 0.0)
                },
                padding: Insets::all(PAD),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let inner = (width - 2.0 * PAD).max(160.0);
        let issue_visible = matches!(self.phase, ApplyPhase::Rejected(_))
            || self.settings.preset_rejection().is_some();
        let confirm_visible = self.confirm.is_some();
        let subtitle_visible = !self.subtitle_text.is_empty();
        let chrome = chrome_height(subtitle_visible, issue_visible, confirm_visible);
        let scroll_height = (height - chrome).max(18.0);
        self.sheet_height = height;
        self.chrome_seen = chrome;
        module.ui.set_style(self.title_label, fixed((inner - 76.0).max(40.0), 28.0));
        module.ui.set_style(self.custom_badge, fixed(68.0, 28.0));
        module.ui.set_style(self.subtitle_label, fixed(inner, SUBTITLE_HEIGHT));
        module.ui.set_style(self.status, fixed(inner, 18.0));
        module.ui.set_style(self.issue, fixed(inner, ISSUE_HEIGHT));
        module.ui.set_style(
            self.confirm_box,
            Style {
                size: Vec2::new(inner, CONFIRM_HEIGHT),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        module
            .ui
            .set_style(self.confirm_line, fixed((inner - 216.0).max(40.0), 48.0));
        module.ui.set_style(self.scroll, {
            let mut style = fixed(inner, scroll_height);
            style.layout = Layout::Stack {
                direction: Direction::Vertical,
                spacing: ROW_SPACING,
                stretch: false,
            };
            style
        });
        let gap = 6.0;
        module.ui.set_style(
            self.footer,
            Style {
                size: Vec2::new(inner, 40.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: gap,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let avail = (inner - 3.0 * gap).max(120.0);
        let weights = [1.35f32, 0.9, 0.9, 0.9];
        let weight_sum: f32 = weights.iter().sum();
        for (button, weight) in [self.reset, self.discard, self.apply, self.close]
            .into_iter()
            .zip(weights)
        {
            let bw = (avail * weight / weight_sum).floor().max(24.0);
            module.ui.set_style(button, fixed(bw, 34.0));
        }
        module.ui.invalidate();
    }

    fn build(ui: &mut Ui, settings: &Settings, title_text: &str) -> Built {
        let inner = WIDTH - 2.0 * PAD;
        let mut presets: Vec<(String, WidgetId)> = Vec::new();
        let mut facts: Vec<WidgetId> = Vec::new();
        let mut rows: Vec<Row> = Vec::new();

        let sheet = ui.add(
            Panel::new()
                .with_surface(SurfaceRole::Panel)
                .with_radius(12.0),
        );

        let header_row = ui.add_child(sheet, Group);
        ui.set_style(
            header_row,
            Style {
                size: Vec2::new(inner, 28.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let mut title = Label::new(title_text.to_owned());
        title.size = 22.0;
        let title_id = ui.add_child(header_row, title);
        ui.set_style(title_id, fixed(inner - 76.0, 28.0));

        let mut custom = Label::new("Custom");
        custom.size = 13.0;
        custom.color = Some(Color::rgba(0.47, 0.67, 1.0, 1.0));
        let custom_badge = ui.add_child(header_row, custom);
        ui.set_style(custom_badge, fixed(68.0, 28.0));
        ui.set_visible(custom_badge, false);

        let mut subtitle = Label::new("");
        subtitle.size = 13.0;
        subtitle.color = Some(dim());
        let subtitle_id = ui.add_child(sheet, subtitle);
        ui.set_style(subtitle_id, fixed(inner, SUBTITLE_HEIGHT));
        ui.set_visible(subtitle_id, false);

        let status = ui.add_child(sheet, Label::new(""));
        ui.set_style(status, fixed(inner, 18.0));
        if let Some(label) = ui.get_mut::<Label>(status) {
            label.size = 13.0;
        }

        let issue = ui.add_child(sheet, Label::new(""));
        ui.set_style(issue, fixed(inner, ISSUE_HEIGHT));
        if let Some(label) = ui.get_mut::<Label>(issue) {
            label.size = 13.0;
            label.color = Some(caution());
        }
        ui.set_visible(issue, false);

        let confirm_box = ui.add_child(sheet, Group);
        ui.set_style(
            confirm_box,
            Style {
                size: Vec2::new(inner, CONFIRM_HEIGHT),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let confirm_line = ui.add_child(confirm_box, Label::new(""));
        ui.set_style(confirm_line, fixed(inner - 216.0, 48.0));
        if let Some(label) = ui.get_mut::<Label>(confirm_line) {
            label.size = 13.0;
            label.color = Some(caution());
        }
        let mut keep = Button::new("Keep");
        keep.primary = true;
        let keep = ui.add_child(confirm_box, keep);
        ui.set_style(keep, fixed(100.0, 32.0));
        let go_back = ui.add_child(confirm_box, Button::new("Go back"));
        ui.set_style(go_back, fixed(100.0, 32.0));
        ui.set_visible(confirm_box, false);

        let scroll = ui.add_child(
            sheet,
            ScrollPanel::new().with_padding(Insets::new(0.0, 0.0, 12.0, 0.0)),
        );

        // Presets
        let heading = ui.add_child(scroll, Label::new("Preset"));
        ui.set_style(heading, fixed(inner - 12.0, HEADING_HEIGHT));
        if let Some(label) = ui.get_mut::<Label>(heading) {
            label.size = 16.0;
            label.color = Some(Color::rgba(0.47, 0.67, 1.0, 1.0));
        }
        let preset_row = ui.add_child(scroll, Group);
        ui.set_style(
            preset_row,
            Style {
                size: Vec2::new(inner - 12.0, 36.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        for preset in settings.presets() {
            let id = ui.add_child(preset_row, Button::new(preset.name.clone()));
            ui.set_style(id, fixed(110.0, 32.0));
            presets.push((preset.name.clone(), id));
        }

        // What is running
        let heading = ui.add_child(scroll, Label::new("Running now"));
        ui.set_style(heading, fixed(inner - 12.0, HEADING_HEIGHT));
        if let Some(label) = ui.get_mut::<Label>(heading) {
            label.size = 16.0;
            label.color = Some(Color::rgba(0.47, 0.67, 1.0, 1.0));
        }
        for _ in 0..FACT_SLOTS {
            let id = ui.add_child(scroll, Label::new(""));
            ui.set_style(id, fixed(inner - 12.0, 22.0));
            if let Some(label) = ui.get_mut::<Label>(id) {
                label.size = 13.0;
            }
            ui.set_visible(id, false);
            facts.push(id);
        }

        // Rows, a section to a group
        let groups: Vec<String> = settings.groups().iter().map(|g| (*g).to_owned()).collect();
        for group in groups {
            let heading = ui.add_child(scroll, Label::new(group.clone()));
            ui.set_style(heading, fixed(inner - 12.0, HEADING_HEIGHT));
            if let Some(label) = ui.get_mut::<Label>(heading) {
                label.size = 16.0;
                label.color = Some(Color::rgba(0.47, 0.67, 1.0, 1.0));
            }
            let group_rows: Vec<_> = settings.in_group(&group).cloned().collect();
            for setting in group_rows {
                let block = ui.add_child(scroll, Group);
                ui.set_style(
                    block,
                    Style {
                        size: Vec2::new(inner - 12.0, ROW_HEIGHT + NOTE_HEIGHT),
                        layout: Layout::Stack {
                            direction: Direction::Vertical,
                            spacing: 0.0,
                            stretch: false,
                        },
                        ..Style::default()
                    },
                );
                let line = ui.add_child(block, Group);
                ui.set_style(
                    line,
                    Style {
                        size: Vec2::new(inner - 12.0, ROW_HEIGHT),
                        layout: Layout::Stack {
                            direction: Direction::Horizontal,
                            spacing: 8.0,
                            stretch: false,
                        },
                        ..Style::default()
                    },
                );
                let name = ui.add_child(line, Label::new(setting.label.clone()));
                ui.set_style(name, fixed(NAME_WIDTH, ROW_HEIGHT));
                if let Some(label) = ui.get_mut::<Label>(name) {
                    label.size = 14.0;
                }
                let control = match setting.kind {
                    Kind::Toggle => {
                        let id = ui.add_child(line, Toggle::new(""));
                        ui.set_style(id, fixed(CONTROL_WIDTH, ROW_HEIGHT));
                        id
                    }
                    Kind::Choice => {
                        let id = ui.add_child(line, Selector::new(setting.choices.clone()));
                        ui.set_style(id, fixed(CONTROL_WIDTH, ROW_HEIGHT));
                        id
                    }
                    Kind::Range => {
                        let mut slider = Slider::new(setting.min, setting.max, setting.requested());
                        slider.step = setting.step;
                        let id = ui.add_child(line, slider);
                        ui.set_style(id, fixed(CONTROL_WIDTH, ROW_HEIGHT));
                        id
                    }
                };
                let note = ui.add_child(block, Label::new(""));
                ui.set_style(note, fixed(inner - 12.0, NOTE_HEIGHT));
                if let Some(label) = ui.get_mut::<Label>(note) {
                    label.size = 11.0;
                    label.color = Some(dim());
                }
                rows.push(Row {
                    id: setting.id.clone(),
                    kind: setting.kind,
                    name,
                    control,
                    note,
                    refused: None,
                });
            }
        }

        let height = content_height(settings, 0);
        if let Some(scroll) = ui.get_mut::<ScrollPanel>(scroll) {
            scroll.wheel_step = ROW_HEIGHT + NOTE_HEIGHT;
            scroll.set_content_height(height);
        }

        // The footer
        let footer = ui.add_child(sheet, Group);
        ui.set_style(
            footer,
            Style {
                size: Vec2::new(inner, 40.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let reset = ui.add_child(footer, Button::new("Reset defaults"));
        ui.set_style(reset, fixed(120.0, 34.0));
        let discard = ui.add_child(footer, Button::new("Discard"));
        ui.set_style(discard, fixed(90.0, 34.0));
        let mut apply = Button::new("Apply");
        apply.primary = true;
        let apply = ui.add_child(footer, apply);
        ui.set_style(apply, fixed(90.0, 34.0));
        let close = ui.add_child(footer, Button::new("Close"));
        ui.set_style(close, fixed(90.0, 34.0));
        ui.set_visible(sheet, false);

        let w = hint_width(DEFAULT_HINT);
        let hint_panel = ui.add(
            Panel::new()
                .with_color(hint_panel_color(HINT_MAX_OPACITY))
                .with_radius(8.0),
        );
        ui.set_style(
            hint_panel,
            Style {
                size: Vec2::new(w, HINT_HEIGHT),
                anchor: Origin::BottomLeft,
                pivot: Some(Origin::BottomLeft),
                position: Vec2::new(MARGIN, -MARGIN),
                padding: Insets::new(12.0, 0.0, 12.0, 0.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 0.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let mut hint_text = Label::new(DEFAULT_HINT);
        hint_text.size = 13.0;
        hint_text.color = Some(hint_text_color(HINT_MAX_OPACITY));
        let hint_label = ui.add_child(hint_panel, hint_text);
        ui.set_style(hint_label, fixed((w - 24.0).max(16.0), HINT_HEIGHT));

        Built {
            sheet,
            title: title_id,
            custom_badge,
            subtitle: subtitle_id,
            scroll,
            status,
            issue,
            confirm_box,
            confirm_line,
            keep,
            go_back,
            reset,
            discard,
            apply,
            close,
            footer,
            rows,
            presets,
            facts,
            hint_panel,
            hint_label,
        }
    }

    /// Puts the settings on the widgets.
    fn sync(&mut self, compositor: &mut UiCompositor) {
        self.seen_version = self.settings.version();
        let pending = self.settings.has_pending();
        let applying = self.phase == ApplyPhase::Applying;
        let confirming = self.confirm.is_some();
        let rejected = match &self.phase {
            ApplyPhase::Rejected(reason) => Some(reason.clone()),
            _ => None,
        };
        let preview = if !applying && !confirming && rejected.is_none() && !pending {
            self.preview_preset(compositor)
                .map(|preset| format!("Preview {}: {}", preset.name, preset.description))
        } else {
            None
        };
        let status = if applying {
            "Applying…".to_owned()
        } else if confirming {
            "Display changed. Keep it?".to_owned()
        } else if rejected.is_some() {
            "Could not apply. See details.".to_owned()
        } else if pending {
            "Changes ready to apply.".to_owned()
        } else if let Some(preview) = preview {
            preview
        } else if self.phase == ApplyPhase::Applied {
            match &self.save_note {
                Some(Ok(())) => "Applied and saved.".to_owned(),
                Some(Err(error)) => format!("Applied, not saved: {error}"),
                None => "Applied. It lasts until the program ends.".to_owned(),
            }
        } else {
            "Nothing staged.".to_owned()
        };
        let status_color = if rejected.is_some() || matches!(self.save_note, Some(Err(_))) {
            caution()
        } else {
            dim()
        };
        let confirm_text = self.confirm.as_ref().map(|confirm| {
            format!(
                "Keep these display settings? Going back in {} s.",
                confirm.remaining.ceil().max(0.0) as u32
            )
        });

        let Some(module) = compositor.module_mut(self.module) else {
            return;
        };
        let ui = &mut module.ui;

        for row in &self.rows {
            let Some(setting) = self.settings.get(&row.id) else {
                continue;
            };
            let blocked = setting.unavailable.clone();
            match setting.kind {
                Kind::Choice => {
                    if let Some(selector) = ui.get_mut::<Selector>(row.control) {
                        if selector.options() != setting.choices.as_slice() {
                            selector.set_options(setting.choices.clone());
                        }
                        selector.set_index(setting.requested_index());
                    }
                }
                Kind::Toggle => {
                    if let Some(toggle) = ui.get_mut::<Toggle>(row.control) {
                        toggle.on = setting.is_on();
                    }
                }
                Kind::Range => {
                    if let Some(slider) = ui.get_mut::<Slider>(row.control) {
                        slider.value = setting.requested();
                    }
                }
            }
            ui.set_enabled(row.control, blocked.is_none() && !applying && !confirming);

            let (note, color) = if let Some(refused) = &row.refused {
                (refused.clone(), caution())
            } else if let Some(reason) = blocked {
                (reason, dim())
            } else if setting.pending() {
                (
                    format!(
                        "On apply: {}   (running {})",
                        setting.requested_text(),
                        setting.running_text()
                    ),
                    caution(),
                )
            } else if setting.kind == Kind::Range {
                (setting.requested_text(), dim())
            } else {
                (setting.description.clone(), dim())
            };
            if let Some(label) = ui.get_mut::<Label>(row.note) {
                label.set_text(note);
                label.color = Some(color);
            }
            if let Some(label) = ui.get_mut::<Label>(row.name) {
                label.color = Some(if setting.pending() {
                    caution()
                } else {
                    bright()
                });
            }
        }

        let active = self
            .settings
            .active_preset()
            .map(|preset| preset.name.clone());
        ui.set_visible(self.custom_badge, !self.presets.is_empty() && active.is_none());
        if let Some(label) = ui.get_mut::<Label>(self.title_label) {
            label.set_text(self.title.clone());
        }
        for (name, id) in &self.presets {
            ui.set_enabled(*id, !applying && !confirming);
            if let Some(button) = ui.get_mut::<Button>(*id) {
                button.set_selected(active.as_deref() == Some(name.as_str()));
            }
        }

        if let Some(label) = ui.get_mut::<Label>(self.status) {
            label.set_text(status);
            label.color = Some(status_color);
        }
        let issue = rejected.or_else(|| self.settings.preset_rejection().map(str::to_owned));
        let issue_visible = issue.is_some();
        let confirm_visible = confirm_text.is_some();
        let recovery = issue
            .as_deref()
            .and_then(|reason| self.recovery_hint.as_mut().and_then(|hint| hint(reason)))
            .unwrap_or_else(|| "Edit the settings or choose Discard to keep what runs.".to_owned());
        ui.set_visible(self.issue, issue_visible);
        if let (Some(text), Some(label)) = (issue, ui.get_mut::<Label>(self.issue)) {
            label.set_text(format!("{text}\n{recovery}"));
        }
        ui.set_visible(self.confirm_box, confirm_visible);
        if let (Some(text), Some(label)) = (confirm_text, ui.get_mut::<Label>(self.confirm_line)) {
            label.set_text(text);
        }

        let chrome = chrome_height(!self.subtitle_text.is_empty(), issue_visible, confirm_visible);
        if (chrome - self.chrome_seen).abs() > 0.5 {
            self.chrome_seen = chrome;
            let width = if self.narrow == Some(true) {
                (compositor.screen().width - 2.0 * MARGIN).max(200.0)
            } else {
                WIDTH
            };
            let inner = (width - 2.0 * PAD).max(160.0);
            let scroll_height = (self.sheet_height - chrome).max(18.0);
            if let Some(module) = compositor.module_mut(self.module) {
                module.ui.set_style(self.scroll, {
                    let mut style = fixed(inner, scroll_height);
                    style.layout = Layout::Stack {
                        direction: Direction::Vertical,
                        spacing: ROW_SPACING,
                        stretch: false,
                    };
                    style
                });
            }
        }

        if let Some(module) = compositor.module_mut(self.module) {
            let ui = &mut module.ui;
            ui.set_enabled(self.discard, (pending || issue_visible) && !applying && !confirming);
            ui.set_enabled(self.apply, pending && !applying && !confirming);
            ui.set_enabled(self.reset, !applying && !confirming);
            ui.invalidate();
        }
    }
}
