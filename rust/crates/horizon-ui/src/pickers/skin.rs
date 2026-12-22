use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind};

use super::host::PickerStage;
use super::selector::{Selector, SelectorOutcome};
use crate::skin::{AssetResolver, SkinLoadError, SkinPack};
use crate::{Action, Cursor, EventCtx, Paint, Ui, Widget};

const NO_THEMES: &str = "one look";
const SKIN_WIDTH: f32 = 260.0;
const THEME_WIDTH: f32 = 200.0;
const SPACING: f32 = 10.0;
const SWATCH_AREA_W: f32 = 56.0;

#[derive(Clone, Debug, PartialEq)]
pub struct SkinOption {
    pub name: String,
    pub title: String,
    pub themes: Vec<String>,
    pub usual_theme: Option<String>,
    pub swatches: Vec<Color>,
}

impl SkinOption {
    pub fn new(name: impl Into<String>, title: impl Into<String>, themes: Vec<String>) -> Self {
        let usual_theme = themes.first().cloned();
        Self {
            name: name.into(),
            title: title.into(),
            themes,
            usual_theme,
            swatches: Vec::new(),
        }
    }

    pub fn with_usual_theme(mut self, theme: impl Into<String>) -> Self {
        self.usual_theme = Some(theme.into());
        self
    }

    pub fn with_swatches(mut self, swatches: Vec<Color>) -> Self {
        self.swatches = swatches;
        self
    }
}

/// What the [`SkinPicker`] asks the app to do: dress the UI in the skin `skin` in its theme `theme`. It is made
/// when either selector steps (a [`Preview`](PickerStage::Preview)), when the choice is kept (a
/// [`Commit`](PickerStage::Commit)) and when it is put back ([`Revert`](PickerStage::Revert)); see
/// [`SkinPicker::take_request`].
#[derive(Clone, Debug, PartialEq)]
pub struct SkinRequest {
    pub stage: PickerStage,
    /// The name of the skin, [`SkinOption::name`].
    pub skin: String,
    /// What the skin is called to the person, [`SkinOption::title`].
    pub title: String,
    /// The theme of the skin, `None` for a skin with one look.
    pub theme: Option<String>,
}

impl SkinRequest {
    /// Loads the skin from `path` in the theme asked for and puts the UI in it, with its sprites resolved through
    /// `resolver`. The app says where the skin of this name is.
    pub fn apply(
        &self,
        ui: &mut Ui,
        path: &str,
        resolver: &impl AssetResolver,
    ) -> Result<(), SkinLoadError> {
        let pack = SkinPack::load_themed(path, resolver, self.theme.as_deref())?;
        ui.use_skin(pack, resolver);
        Ok(())
    }
}

/// Paired Skin + Theme selector matching `Horizon.UI.Components.SkinPicker`.
///
/// Switching skins updates the theme selector to that skin's available themes (or
/// disables it with `"one look"` when a skin has no sub-themes). Supports keyboard
/// `Tab` / `Up` / `Down` to switch between Skin and Theme selectors, `Left` / `Right`
/// to step, `Enter` to commit (`Action::Submitted`), and `Escape` to revert.
#[derive(Clone, Debug)]
pub struct SkinPicker {
    available: Vec<SkinOption>,
    pub skins: Selector,
    pub themes: Selector,
    pub enabled: bool,
    focused_part: usize, // 0 = skins, 1 = themes
    original_skin: usize,
    original_theme: usize,
    pending: Option<SkinRequest>,
}

impl Default for SkinPicker {
    fn default() -> Self {
        Self::with_default_presets()
    }
}

impl SkinPicker {
    pub fn new(available: Vec<SkinOption>) -> Self {
        let mut picker = Self {
            available,
            skins: Selector::default(),
            themes: Selector::default(),
            enabled: true,
            focused_part: 0,
            original_skin: 0,
            original_theme: 0,
            pending: None,
        };
        picker.sync_from_available(true);
        picker.commit();
        picker
    }

    pub fn with_default_presets() -> Self {
        Self::new(vec![
            SkinOption::new(
                "horizon_graphite",
                "Horizon Graphite",
                vec!["Dark".into(), "Midnight".into(), "Light".into()],
            )
            .with_usual_theme("Dark")
            .with_swatches(vec![
                Color::rgb8(15, 17, 22),
                Color::rgb8(24, 25, 32),
                Color::rgb8(86, 156, 255),
            ]),
            SkinOption::new("dead_revolver", "Dead Revolver", Vec::new()).with_swatches(vec![
                Color::rgb8(24, 20, 34),
                Color::rgb8(46, 38, 62),
                Color::rgb8(255, 176, 64),
            ]),
        ])
    }

    pub fn available(&self) -> &[SkinOption] {
        &self.available
    }

    /// The names of the [`Action::Custom`] a picker emits when it has a request for the app, one per
    /// [`PickerStage`]: `skin.preview`, `skin.commit` and `skin.revert`.
    #[must_use]
    pub fn request_action(stage: PickerStage) -> &'static str {
        match stage {
            PickerStage::Preview => "skin.preview",
            PickerStage::Commit => "skin.commit",
            PickerStage::Revert => "skin.revert",
        }
    }

    /// Whether `tag` is one of [`request_action`](Self::request_action).
    #[must_use]
    pub fn is_request_action(tag: &str) -> bool {
        [
            PickerStage::Preview,
            PickerStage::Commit,
            PickerStage::Revert,
        ]
        .into_iter()
        .any(|stage| Self::request_action(stage) == tag)
    }

    /// What the picker has asked of the app since it was last taken, the latest of it.
    #[must_use]
    pub fn pending_request(&self) -> Option<&SkinRequest> {
        self.pending.as_ref()
    }

    /// Takes the request the picker made last, for the app to carry out. A host that gets the `skin.*`
    /// actions from [`Ui::drain_actions`](crate::Ui::drain_actions) uses
    /// [`route_picker_action`](super::route_picker_action) instead of calling this itself.
    pub fn take_request(&mut self) -> Option<SkinRequest> {
        self.pending.take()
    }

    /// Asks the app for the skin the picker shows now, as [`SkinRequest`]s do, without the person having
    /// touched it. `None` while there are no skins to pick from.
    pub fn request(&mut self, stage: PickerStage) -> Option<SkinRequest> {
        let skin = self.selected_skin()?;
        let request = SkinRequest {
            stage,
            skin: skin.name.clone(),
            title: skin.title.clone(),
            theme: self.selected_theme().map(str::to_owned),
        };
        self.pending = Some(request.clone());
        Some(request)
    }

    fn signal(&mut self, ctx: &mut EventCtx, stage: PickerStage) {
        if self.request(stage).is_some() {
            ctx.emit(Action::Custom(Self::request_action(stage).into()));
        }
    }

    pub fn set_available(&mut self, available: Vec<SkinOption>) {
        self.available = available;
        self.sync_from_available(true);
        self.commit();
    }

    pub fn selected_skin(&self) -> Option<&SkinOption> {
        self.available.get(self.skins.index())
    }

    pub fn selected_theme(&self) -> Option<&str> {
        let skin = self.selected_skin()?;
        if skin.themes.is_empty() {
            None
        } else {
            skin.themes.get(self.themes.index()).map(String::as_str)
        }
    }

    pub fn set_selection(&mut self, skin_name: &str, theme_name: Option<&str>) -> bool {
        let Some(skin_idx) = self.available.iter().position(|s| s.name == skin_name) else {
            return false;
        };
        self.skins.set_index(skin_idx);
        self.sync_themes_for_skin(true);
        if let Some(theme) = theme_name {
            self.themes.set_value(theme);
        }
        true
    }

    pub fn set_text_scale(&mut self, scale: f32) {
        self.skins.text_scale = scale;
        self.themes.text_scale = scale;
    }

    pub fn commit(&mut self) {
        self.original_skin = self.skins.index();
        self.original_theme = self.themes.index();
        self.skins.commit();
        self.themes.commit();
    }

    pub fn revert(&mut self) -> bool {
        let changed =
            self.skins.index() != self.original_skin || self.themes.index() != self.original_theme;
        self.skins.set_index(self.original_skin);
        self.sync_themes_for_skin(false);
        self.themes.set_index(self.original_theme);
        changed
    }

    fn sync_from_available(&mut self, use_usual_theme: bool) {
        let titles: Vec<String> = self.available.iter().map(|s| s.title.clone()).collect();
        self.skins.set_options(titles);
        self.sync_themes_for_skin(use_usual_theme);
    }

    fn sync_themes_for_skin(&mut self, use_usual_theme: bool) {
        let Some(skin) = self.available.get(self.skins.index()) else {
            self.themes.set_options([NO_THEMES]);
            self.themes.set_index(0);
            self.themes.enabled = false;
            return;
        };
        if skin.themes.is_empty() {
            self.themes.set_options([NO_THEMES]);
            self.themes.set_index(0);
            self.themes.enabled = false;
        } else {
            self.themes.set_options(skin.themes.clone());
            self.themes.enabled = true;
            if use_usual_theme {
                let target = skin
                    .usual_theme
                    .as_deref()
                    .and_then(|t| skin.themes.iter().position(|x| x == t))
                    .unwrap_or(0);
                self.themes.set_index(target);
            }
        }
    }

    fn part_rects(&self, bounds: Rect) -> (Rect, Rect, Rect) {
        let swatch_w = if bounds.width > 300.0 {
            SWATCH_AREA_W
        } else {
            0.0
        };
        let avail =
            (bounds.width - swatch_w - if swatch_w > 0.0 { SPACING } else { 0.0 }).max(40.0);
        let ratio = SKIN_WIDTH / (SKIN_WIDTH + THEME_WIDTH);
        let skin_w = ((avail - SPACING) * ratio).max(20.0);
        let theme_w = (avail - SPACING - skin_w).max(20.0);

        let skin_rect = Rect::new(bounds.x, bounds.y, skin_w, bounds.height);
        let theme_rect = Rect::new(
            skin_rect.right() + SPACING,
            bounds.y,
            theme_w,
            bounds.height,
        );
        let swatch_rect = Rect::new(
            theme_rect.right() + SPACING,
            bounds.y,
            swatch_w,
            bounds.height,
        );
        (skin_rect, theme_rect, swatch_rect)
    }

    fn selection_summary(&self) -> String {
        let skin_name = self.selected_skin().map(|s| s.name.as_str()).unwrap_or("");
        match self.selected_theme() {
            Some(theme) => format!("{skin_name}:{theme}"),
            None => skin_name.to_owned(),
        }
    }
}

impl Widget for SkinPicker {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let s = self.skins.measure(font, available);
        let t = self.themes.measure(font, available);
        Vec2::new(
            SKIN_WIDTH + THEME_WIDTH + SPACING * 2.0 + SWATCH_AREA_W,
            s.y.max(t.y),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let active = self.enabled && ctx.enabled;
        let (skin_rect, theme_rect, swatch_rect) = self.part_rects(ctx.bounds);

        self.skins.paint_in(
            ctx.canvas,
            ctx.font,
            ctx.theme,
            skin_rect,
            ctx.focused && self.focused_part == 0,
            ctx.hovered,
            ctx.pressed && self.focused_part == 0,
            active,
        );
        self.themes.paint_in(
            ctx.canvas,
            ctx.font,
            ctx.theme,
            theme_rect,
            ctx.focused && self.focused_part == 1,
            ctx.hovered,
            ctx.pressed && self.focused_part == 1,
            active,
        );

        if swatch_rect.width > 0.0 {
            if let Some(skin) = self.selected_skin() {
                let colors = if skin.swatches.is_empty() {
                    vec![ctx.theme.background, ctx.theme.surface, ctx.theme.accent]
                } else {
                    skin.swatches.clone()
                };
                let dot_r = 6.0;
                let step = 16.0;
                let total_w = (colors.len().min(3) as f32 - 1.0) * step;
                let start_x = swatch_rect.center().x - total_w * 0.5;
                let cy = swatch_rect.center().y;
                for (i, c) in colors.into_iter().take(3).enumerate() {
                    let center = Vec2::new(start_x + i as f32 * step, cy);
                    ctx.canvas.circle(center, dot_r, c);
                    ctx.canvas.stroke_rect(
                        Rect::from_min_size(center - Vec2::splat(dot_r), Vec2::splat(dot_r * 2.0)),
                        dot_r,
                        1.0,
                        ctx.theme.border,
                    );
                }
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        let (skin_rect, theme_rect, _) = self.part_rects(ctx.bounds);

        match &event.event {
            InputEvent::Pointer(p)
                if matches!(
                    p.kind,
                    PointerKind::Mouse | PointerKind::Touch | PointerKind::Pen
                ) =>
            {
                if p.phase == Phase::Down && p.button == MouseButton::Left {
                    if skin_rect.contains(p.position) {
                        self.focused_part = 0;
                    } else if theme_rect.contains(p.position) && self.themes.enabled {
                        self.focused_part = 1;
                    }
                }
                if self.focused_part == 0 || skin_rect.contains(p.position) {
                    if let SelectorOutcome::Stepped(_) =
                        self.skins.handle_event_in(ctx, skin_rect, event)
                    {
                        self.sync_themes_for_skin(true);
                        ctx.emit(Action::Selected(self.skins.index()));
                        ctx.emit(Action::Changed);
                        self.signal(ctx, PickerStage::Preview);
                        return;
                    }
                }
                if self.focused_part == 1 || theme_rect.contains(p.position) {
                    if let SelectorOutcome::Stepped(_) =
                        self.themes.handle_event_in(ctx, theme_rect, event)
                    {
                        ctx.emit(Action::Changed);
                        self.signal(ctx, PickerStage::Preview);
                        return;
                    }
                }
            }
            InputEvent::Scroll(_) => {
                if skin_rect.contains(event.mouse) {
                    if let SelectorOutcome::Stepped(_) =
                        self.skins.handle_event_in(ctx, skin_rect, event)
                    {
                        self.sync_themes_for_skin(true);
                        ctx.emit(Action::Selected(self.skins.index()));
                        ctx.emit(Action::Changed);
                        self.signal(ctx, PickerStage::Preview);
                    }
                } else if theme_rect.contains(event.mouse) && self.themes.enabled {
                    if let SelectorOutcome::Stepped(_) =
                        self.themes.handle_event_in(ctx, theme_rect, event)
                    {
                        ctx.emit(Action::Changed);
                        self.signal(ctx, PickerStage::Preview);
                    }
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => match *key {
                Key::Up | Key::Down => {
                    ctx.consume();
                    if self.themes.enabled {
                        self.focused_part = 1 - self.focused_part;
                    } else {
                        self.focused_part = 0;
                    }
                }
                // Tab goes from the skins to the themes and back, and past either end leaves.
                Key::Tab => {
                    let next = if event.modifiers.shift {
                        self.focused_part.checked_sub(1)
                    } else if self.focused_part == 0 && self.themes.enabled {
                        Some(1)
                    } else {
                        None
                    };
                    if let Some(next) = next {
                        self.focused_part = next;
                        ctx.consume();
                        ctx.redraw();
                    }
                }
                Key::Escape => {
                    ctx.consume();
                    if self.revert() {
                        ctx.emit(Action::Changed);
                        ctx.emit(Action::Custom("reverted".into()));
                        self.signal(ctx, PickerStage::Revert);
                    }
                }
                Key::Enter => {
                    ctx.consume();
                    self.commit();
                    ctx.emit(Action::Submitted(self.selection_summary()));
                    self.signal(ctx, PickerStage::Commit);
                }
                _ => {
                    if self.focused_part == 0 {
                        match self.skins.handle_event_in(ctx, skin_rect, event) {
                            SelectorOutcome::Stepped(_) => {
                                self.sync_themes_for_skin(true);
                                ctx.emit(Action::Selected(self.skins.index()));
                                ctx.emit(Action::Changed);
                                self.signal(ctx, PickerStage::Preview);
                            }
                            SelectorOutcome::Committed => {
                                self.commit();
                                ctx.emit(Action::Submitted(self.selection_summary()));
                                self.signal(ctx, PickerStage::Commit);
                            }
                            SelectorOutcome::Reverted => {
                                if self.revert() {
                                    ctx.emit(Action::Changed);
                                    ctx.emit(Action::Custom("reverted".into()));
                                    self.signal(ctx, PickerStage::Revert);
                                }
                            }
                            SelectorOutcome::None => {}
                        }
                    } else if self.themes.enabled {
                        match self.themes.handle_event_in(ctx, theme_rect, event) {
                            SelectorOutcome::Stepped(_) => {
                                ctx.emit(Action::Changed);
                                self.signal(ctx, PickerStage::Preview);
                            }
                            SelectorOutcome::Committed => {
                                self.commit();
                                ctx.emit(Action::Submitted(self.selection_summary()));
                                self.signal(ctx, PickerStage::Commit);
                            }
                            SelectorOutcome::Reverted => {
                                if self.revert() {
                                    ctx.emit(Action::Changed);
                                    ctx.emit(Action::Custom("reverted".into()));
                                    self.signal(ctx, PickerStage::Revert);
                                }
                            }
                            SelectorOutcome::None => {}
                        }
                    }
                }
            },
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn wants_tab(&self) -> bool {
        self.enabled && self.themes.enabled
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.enabled {
            return None;
        }
        let (skin_rect, theme_rect, _) = self.part_rects(bounds);
        (skin_rect.contains(point) || (self.themes.enabled && theme_rect.contains(point)))
            .then_some(Cursor::Pointer)
    }
}
