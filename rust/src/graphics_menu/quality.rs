//! Live, per-preset graphics controls for games and editor viewports.
//!
//! Install a window with [`crate::GameEngine::set_graphics_window`] or use
//! [`GraphicsWindow3D::event`] and [`GraphicsWindow3D::draw`] in an editor.
//! The menu changes a preview only. Escape cancels every uncommitted preset.
use crate::components3d::{ByHand3D, Quality3D};
use crate::graphics::{Canvas, Card, Font, GraphicsDevice};
use crate::input::{Event, GamepadInput, InputEvent, InputState, Key, MouseButton, Phase};
use crate::render3d::Stats3D;
use crate::video::{Latency, PresentationReport, VideoSettings, WarpMode};
use glam::Vec2;
use horizon_core::{Color, Rect};

mod panel;
mod profiles;
mod rows;
mod support;
#[cfg(test)]
mod tests;

use panel::{Layout, Target};
pub use profiles::{GraphicsProfiles3D, Preset3D};
use rows::{PRESETS, Row, SECTIONS};
pub use support::GraphicsSupport3D;
use support::GraphicsSupport3D as Support;

/// The same window can live inside a tool viewport, or above a game.
/// The editor may preview rendering changes, but it never paces its own
/// main event loop or enables interpolation on a docked viewport.
pub struct GraphicsWindow3D {
    saved: GraphicsProfiles3D,
    preview: GraphicsProfiles3D,
    file: Option<profiles::File>,
    pub shortcut: Option<Key>,
    support: Support,
    observed: Option<crate::render3d::Settings3D>,
    open: bool,
    closing: bool,
    editor: bool,
    section: usize,
    focus: Target,
    hover: Option<Target>,
    pointer: Option<Vec2>,
    keyboard: bool,
    scroll: f32,
    error: Option<String>,
    applied: bool,
    font: Font,
    bold: Font,
    timing: Timing,
    last_event: Option<(&'static str, bool)>,
    moving: Option<Vec2>,
    offset: Option<Vec2>,
    pub(crate) restore_grab: Option<bool>,
    pub(crate) added_stats: bool,
}

/// Menu open time is the only time spent collecting UI statistics.
#[derive(Default)]
struct Timing {
    dt: f32,
    frames: u32,
    fps: Option<f32>,
}

impl Default for GraphicsWindow3D {
    fn default() -> Self {
        Self::new(Default::default())
    }
}

impl GraphicsWindow3D {
    /// A session-only menu. Games with their own preference storage can
    /// persist [`Self::applied`] after [`Self::take_applied`].
    pub fn new(profiles: GraphicsProfiles3D) -> Self {
        let font = Font::default();
        let bold = font.with_weight(0.022);
        Self {
            saved: profiles.clone(),
            preview: profiles,
            file: None,
            shortcut: Some(Key::F2),
            support: Support::default(),
            observed: None,
            open: false,
            closing: false,
            editor: false,
            section: 0,
            focus: Target::Preset(0),
            hover: None,
            pointer: None,
            keyboard: true,
            scroll: 0.,
            error: None,
            applied: false,
            font,
            bold,
            timing: Timing::default(),
            last_event: None,
            moving: None,
            offset: None,
            restore_grab: None,
            added_stats: false,
        }
    }

    /// Load the program's player preferences. On error leave the original
    /// file intact. A host can still install a session-only menu.
    pub fn for_game(name: &str) -> Result<Self, String> {
        let (file, profiles) = profiles::File::new(name)?;
        Ok(Self { file: Some(file), ..Self::new(profiles) })
    }

    pub fn in_editor(mut self) -> Self {
        self.editor = true;
        self.shortcut = None;
        self
    }

    pub fn set_support(&mut self, support: GraphicsSupport3D) {
        self.support = support;
    }

    pub fn support(&self) -> &GraphicsSupport3D {
        &self.support
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn changed(&self) -> bool {
        self.preview != self.saved
    }
    pub fn applied(&self) -> &GraphicsProfiles3D {
        &self.saved
    }
    pub fn preview(&self) -> &GraphicsProfiles3D {
        &self.preview
    }
    pub fn take_applied(&mut self) -> bool {
        std::mem::take(&mut self.applied)
    }
    pub fn open(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.closing = false;
        self.pointer = None;
        self.hover = None;
        self.keyboard = true;
        self.focus = Target::Preset(self.selected());
        self.timing = Default::default();
        self.last_event = None;
        self.scroll = 0.;
    }
    /// An external host may replace the editor preset on a toolbar change.
    pub fn choose(&mut self, preset: Quality3D) {
        if !self.open {
            self.saved.selected = preset;
        }
        self.preview.selected = preset;
        self.focus = Target::Preset(self.selected());
    }
    /// Keep a viewport toolbar and this window on the same preset.
    /// Toolbar edits are already applied. Do not overwrite a pending preview.
    pub fn sync_view(&mut self, quality: Quality3D, values: ByHand3D) {
        if self.open {
            return;
        }
        self.choose(quality);
        let mut preset = self.saved.current();
        preset.graphics = values;
        self.saved.set_current(preset);
        self.preview.clone_from(&self.saved);
    }

    /// Retain resolved values only while the menu is open. They include
    /// changes made by the camera, scene environment and scripts.
    pub fn observe(&mut self, view: &crate::render3d::Settings3D) {
        if self.open {
            self.observed = Some(view.clone());
        }
    }

    pub fn revert(&mut self) {
        self.preview.clone_from(&self.saved);
        self.error = None;
        self.last_event = None;
    }
    pub fn close(&mut self) {
        self.revert();
        self.open = false;
        self.observed = None;
        self.moving = None;
    }
    pub fn apply(&mut self) -> Result<(), String> {
        self.preview.validate()?;
        if !self.changed() {
            return Ok(());
        }
        if let Some(file) = &mut self.file {
            file.save(&self.preview)?;
        }
        self.saved.clone_from(&self.preview);
        self.applied = true;
        self.error = None;
        self.last_event = Some((if self.file.is_some() { "Settings saved" } else { "Settings applied" }, false));
        Ok(())
    }

    fn sections(&self) -> &'static [(&'static str, &'static [Row]); 4] {
        match (self.support.backend.as_str(), self.editor) {
            ("Metal", true) => &rows::METAL_VIEWPORT,
            ("Metal", false) => &rows::METAL_DISPLAY,
            (_, true) => &rows::VIEWPORT,
            (_, false) => &SECTIONS,
        }
    }
    fn rows(&self) -> &'static [Row] {
        self.sections()[self.section].1
    }
    fn selected(&self) -> usize {
        PRESETS.iter().position(|(q, _)| *q == self.preview.selected).unwrap_or_default()
    }
    fn edit_row(&self, row: Row, current: &mut Preset3D, by: i32) -> &'static str {
        let saved = current.graphics.ray_reconstruction;
        if row == Row::Model
            && saved == crate::components3d::Switch3D::Auto
            && self.observed.as_ref().is_some_and(|s| s.dlss.ray_reconstruction)
        {
            current.graphics.ray_reconstruction = crate::components3d::Switch3D::On;
        }
        let label = row.change(current, &self.support, by);
        if row == Row::Model {
            current.graphics.ray_reconstruction = saved;
        }
        label
    }
    fn disabled(&self, row: Row) -> Option<&'static str> {
        let mut current = self.preview.current();
        if current.graphics.upscaling == crate::components3d::Upscaling3D::Auto
            && let Some(s) = &self.observed
        {
            use crate::components3d::Upscaling3D as U;
            use crate::render3d::{MetalFxMode as M, Reconstruction3D as R};
            current.graphics.upscaling = match s.reconstruction {
                R::Native => U::Native,
                R::Dlss(_) => U::Dlaa,
                R::Nis(_) => U::NisQuality,
                R::MetalFx(M::Spatial, _) => U::MetalFxSpatial,
                R::MetalFx(M::Temporal, _) => U::MetalFxQuality,
                R::MetalFx(M::Denoised, _) => U::MetalFxDenoised,
            };
        }
        row.disabled(&self.support, &current)
    }
    fn section(&mut self, index: usize) {
        self.section = index;
        self.focus = Target::Section(index);
        self.scroll = 0.;
        self.error = None;
        self.last_event = None;
    }
    fn change(&mut self, target: Target, by: i32) {
        self.error = None;
        self.last_event = None;
        match target {
            Target::Close => self.close(),
            Target::Reset => self.preview.reset_current(),
            Target::Apply => {
                if let Err(why) = self.apply() {
                    self.error = Some(why)
                }
            }
            Target::Revert => self.revert(),
            Target::Preset(i) => self.choose(PRESETS[i].0),
            Target::Section(i) => self.section(i),
            Target::Row(i, dir) => {
                let row = self.rows()[i];
                if let Some(why) = self.disabled(row) {
                    self.last_event = Some((why, true));
                    return;
                }
                let mut current = self.preview.current();
                self.edit_row(row, &mut current, if dir != 0 { dir } else { by });
                self.preview.set_current(current);
            }
            Target::Grip => {}
        }
    }
    fn layout(&self, area: Rect) -> Layout {
        Layout::new(area, self.rows().len(), self.offset, self.scroll, self.editor)
    }

    fn key(&mut self, key: Key, shift: bool, area: Rect) {
        use Target::*;
        self.keyboard = true;
        self.last_event = None;
        self.hover = None;
        let n = self.rows().len();
        let sign = if matches!(key, Key::Up | Key::Left | Key::PageUp) || (key == Key::Tab && shift) { -1 } else { 1 };
        let next = |i: usize, len: usize| (i as i32 + sign).rem_euclid(len as i32) as usize;
        match key {
            Key::Escape => self.close(),
            Key::PageUp | Key::PageDown => self.section(next(self.section, SECTIONS.len())),
            Key::Up | Key::Down | Key::Tab => {
                let at = match self.focus {
                    Preset(_) => 0,
                    Section(_) => 1,
                    Row(i, _) => 2 + i,
                    Reset => 2 + n,
                    Revert => 3 + n,
                    Apply => 4 + n,
                    Close | Grip => 5 + n,
                };
                self.focus = match next(at, n + 6) {
                    0 => Preset(self.selected()),
                    1 => Section(self.section),
                    i if i < 2 + n => Row(i - 2, 0),
                    i if i == n + 2 => Reset,
                    i if i == n + 3 => Revert,
                    i if i == n + 4 => Apply,
                    _ => Close,
                };
                if let Row(i, _) = self.focus {
                    let layout = self.layout(area);
                    let rect = layout.row(i);
                    let delta = (rect.y - layout.body.y).min(0.) + (rect.bottom() - layout.body.bottom()).max(0.);
                    self.scroll = (layout.scroll + delta).clamp(0., layout.max_scroll);
                }
            }
            Key::Left | Key::Right => match self.focus {
                Preset(i) => self.change(Preset(next(i, PRESETS.len())), 1),
                Section(i) => self.section(next(i, SECTIONS.len())),
                Row(i, _) => self.change(Row(i, 0), sign),
                Reset | Revert | Apply => {
                    let i = match self.focus {
                        Reset => 0,
                        Revert => 1,
                        _ => 2,
                    };
                    self.focus = [Reset, Revert, Apply][next(i, 3)];
                }
                _ => {}
            },
            Key::Enter | Key::Space | Key::KeypadEnter => self.change(self.focus, 1),
            _ => {}
        }
    }

    /// Handle an editor widget event. Ordinary gameplay input is suppressed
    /// until the window closes, including the event that closes it.
    pub fn event(&mut self, area: Rect, event: &Event) -> bool {
        if !self.open {
            return false;
        }
        match &event.event {
            InputEvent::Key { key, down: true, repeat } => {
                if !*repeat && self.shortcut == Some(*key) {
                    self.close()
                } else if !*repeat || matches!(key, Key::Up | Key::Down | Key::Tab) {
                    self.key(*key, event.modifiers.shift, area);
                }
            }
            InputEvent::Pointer(p) => {
                self.keyboard = false;
                self.pointer = Some(p.position);
                if let Some(grab) = self.moving {
                    let layout = self.layout(area);
                    self.offset = Some(
                        (p.position - grab - area.min())
                            .clamp(Vec2::ZERO, (area.size() - layout.panel.size()).max(Vec2::ZERO)),
                    );
                }
                self.hover = self.layout(area).hit(p.position);
                match p.phase {
                    Phase::Down if p.button == MouseButton::Left => {
                        if let Some(target) = self.hover {
                            if target == Target::Grip {
                                self.moving = Some(p.position - self.layout(area).panel.min());
                            } else {
                                self.focus = match target {
                                    Target::Row(i, _) => Target::Row(i, 0),
                                    _ => target,
                                };
                                self.change(target, 1);
                            }
                        }
                    }
                    Phase::Up | Phase::Cancel => self.moving = None,
                    Phase::Move => {
                        self.last_event = None;
                    }
                    _ => {}
                }
            }
            InputEvent::Scroll(s) => {
                let layout = self.layout(area);
                if layout.panel.contains(event.mouse) {
                    self.scroll = (self.scroll.min(layout.max_scroll) - s.pixels(layout.body.size()).y).clamp(0., layout.max_scroll);
                    self.hover = self.layout(area).hit(event.mouse);
                    self.keyboard = false;
                }
            }
            InputEvent::Focus(false) => {
                self.hover = None;
                self.moving = None;
            }
            _ => {}
        }
        true
    }

    // Only wait for controls that can dismiss this menu. Holding a movement
    // key, an analog trigger or a stick should never keep the game paused.
    fn dismissal_held(&self, input: &InputState) -> bool {
        [Key::Escape, Key::Space, Key::Enter, Key::KeypadEnter].into_iter().any(|k| input.down(k))
            || self.shortcut.is_some_and(|k| input.down(k))
            || input.button(MouseButton::Left).down
            || input
                .gamepads
                .connected()
                .any(|pad| [GamepadInput::B, GamepadInput::A, GamepadInput::X].into_iter().any(|k| pad.button(k).down))
    }

    pub(crate) fn input(&mut self, area: Rect, input: &InputState) -> bool {
        if self.closing {
            self.closing = input.focused && self.dismissal_held(input);
            return true;
        }
        if !self.open {
            if !self.shortcut.is_some_and(|k| input.pressed(k)) {
                return false;
            }
            self.open();
            return true;
        }
        for event in input.events() {
            self.event(area, event);
            if !self.open {
                self.closing = self.dismissal_held(input);
                return true;
            }
        }
        use GamepadInput::*;
        if let Some(k) = input.gamepads.connected().find_map(|pad| {
            [
                (DPadLeft, Key::Left),
                (DPadRight, Key::Right),
                (DPadUp, Key::Up),
                (DPadDown, Key::Down),
                (A, Key::Enter),
                (B, Key::Escape),
                (X, Key::Space),
                (LeftBumper, Key::PageUp),
                (RightBumper, Key::PageDown),
            ]
            .into_iter()
            .find_map(|(b, k)| pad.was_pressed(b).then_some(k))
        }) {
            self.key(k, false, area);
            self.closing = !self.open && self.dismissal_held(input);
        }
        true
    }

    /// Paint over an editor viewport. Its redraws are independent of game frames,
    /// so they must not enter the presentation timing or the frame generation rate.
    #[cfg(feature = "editor")]
    pub fn paint_viewport(&mut self, ctx: &mut horizon_ui::Paint<'_>, area: Rect, stats: &Stats3D) {
        self.draw(ctx.canvas, area, 0.0, Some(stats), None);
    }

    /// Paint on the native UI canvas. Render timing uses real frames only.
    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        area: Rect,
        elapsed: f32,
        stats: Option<&Stats3D>,
        video: Option<&PresentationReport>,
    ) {
        if !self.open || area.width < 1. || area.height < 1. {
            return;
        }
        if elapsed.is_finite() && elapsed > 0. {
            self.timing.dt += elapsed;
            self.timing.frames += 1;
            if self.timing.dt >= 0.4 {
                self.timing.fps = Some(self.timing.frames as f32 / self.timing.dt);
                self.timing.dt = 0.;
                self.timing.frames = 0;
            }
        }
        let layout = self.layout(area);
        if !self.keyboard {
            self.hover = self.pointer.and_then(|p| layout.hit(p));
        }
        self.scroll = self.scroll.clamp(0., layout.max_scroll);
        self.paint(canvas, &layout, stats, video);
    }
}
