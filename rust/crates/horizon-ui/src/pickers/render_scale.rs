use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind};

use super::host::PickerStage;
use super::selector::{Selector, SelectorOutcome};
use crate::theme::{InkRole, Tokens};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

const SCALE_VALUES: &[f32] = &[0.0, 1.0, 0.9, 0.8, 0.75, 0.7, 0.6, 0.5, 0.4, 0.33, 0.25];
const SCALE_LABELS: &[&str] = &[
    "Auto (720p)",
    "Native",
    "90%",
    "80%",
    "75%",
    "70%",
    "60%",
    "50%",
    "40%",
    "33%",
    "25%",
];
const SHARPNESS_VALUES: &[f32] = &[0.0, 0.25, 0.5, 0.75, 1.0];
const SHARPNESS_LABELS: &[&str] = &[
    "sharpness 0",
    "sharpness 0.25",
    "sharpness 0.5",
    "sharpness 0.75",
    "sharpness 1",
];
const COMPOSITION_LABELS: &[&str] = &["UI at native resolution", "Entire frame"];
const GAP: f32 = 8.0;
const ROW_GAP: f32 = 6.0;
const READOUT_H: f32 = 20.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderScalePolicy {
    #[default]
    Automatic,
    Density,
    Native,
    Manual,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Upscaler {
    #[default]
    Cas,
    Gsr1,
    Fsr1,
    Bilinear,
    Nearest,
    Custom,
}

impl Upscaler {
    pub const BUILT_IN: &'static [Upscaler] = &[
        Upscaler::Cas,
        Upscaler::Gsr1,
        Upscaler::Fsr1,
        Upscaler::Bilinear,
        Upscaler::Nearest,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Cas => "CAS",
            Self::Gsr1 => "GSR 1",
            Self::Fsr1 => "FSR 1",
            Self::Bilinear => "Bilinear",
            Self::Nearest => "Nearest",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderComposition {
    #[default]
    NativeOverlay,
    WholeFrame,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderScaleSettings {
    pub policy: RenderScalePolicy,
    pub scale: f32,
    pub short_edge: u32,
    pub upscaler: Upscaler,
    pub sharpness: f32,
    pub composition: RenderComposition,
    pub has_custom_upscaler: bool,
}

impl Default for RenderScaleSettings {
    fn default() -> Self {
        Self {
            policy: RenderScalePolicy::Automatic,
            scale: 1.0,
            short_edge: 720,
            upscaler: Upscaler::Cas,
            sharpness: 0.5,
            composition: RenderComposition::NativeOverlay,
            has_custom_upscaler: false,
        }
    }
}

impl RenderScaleSettings {
    pub fn sanitized(self) -> Self {
        let scale = if self.scale.is_finite() {
            self.scale.clamp(0.25, 1.0)
        } else {
            1.0
        };
        let sharpness = if self.sharpness.is_finite() {
            self.sharpness.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let short_edge = self.short_edge.clamp(360, 4320);
        let upscaler = if self.upscaler == Upscaler::Custom && !self.has_custom_upscaler {
            Upscaler::Cas
        } else {
            self.upscaler
        };
        Self {
            policy: self.policy,
            scale,
            short_edge,
            upscaler,
            sharpness,
            composition: self.composition,
            has_custom_upscaler: self.has_custom_upscaler,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderScalePlan {
    pub policy: RenderScalePolicy,
    pub effective_scale: f32,
    pub scene_width: u32,
    pub scene_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub upscaler: Upscaler,
    pub composition: RenderComposition,
    pub active: bool,
}

impl RenderScalePlan {
    pub fn compute(settings: RenderScaleSettings, output: [u32; 2]) -> Self {
        let settings = settings.sanitized();
        let ow = output[0].max(1);
        let oh = output[1].max(1);
        let short = ow.min(oh) as f32;

        let effective_scale = match settings.policy {
            RenderScalePolicy::Automatic | RenderScalePolicy::Density => {
                (settings.short_edge as f32 / short).clamp(0.25, 1.0)
            }
            RenderScalePolicy::Native => 1.0,
            RenderScalePolicy::Manual => settings.scale,
        };

        let sw = ((ow as f32 * effective_scale).round() as u32).clamp(1, ow);
        let sh = ((oh as f32 * effective_scale).round() as u32).clamp(1, oh);
        let active = sw < ow || sh < oh;

        Self {
            policy: settings.policy,
            effective_scale,
            scene_width: sw,
            scene_height: sh,
            output_width: ow,
            output_height: oh,
            upscaler: settings.upscaler,
            composition: settings.composition,
            active,
        }
    }

    pub fn describe(&self, short_edge: u32) -> String {
        let pct = (self.effective_scale * 100.0).round() as u32;
        let policy = match self.policy {
            RenderScalePolicy::Automatic => format!("Auto {short_edge}p ({pct}%)"),
            RenderScalePolicy::Density => format!("By display density, {pct}%"),
            RenderScalePolicy::Manual => format!("{pct}%"),
            RenderScalePolicy::Native => "Native".to_owned(),
        };
        if !self.active {
            return format!(
                "{policy}, rendered at {} x {} without scaling",
                self.output_width, self.output_height
            );
        }
        let ui = match self.composition {
            RenderComposition::WholeFrame => "entire frame",
            RenderComposition::NativeOverlay => "scene only, UI at native resolution",
        };
        format!(
            "{policy}, {ui}: {} x {} upscaled to {} x {} with {}",
            self.scene_width,
            self.scene_height,
            self.output_width,
            self.output_height,
            self.upscaler.name()
        )
    }
}

/// What the [`RenderScalePicker`] asks the app to do: run the renderer at `plan`, worked out from `settings` for
/// the output size the picker knows of. It is made when a selector steps (a [`Preview`](PickerStage::Preview)),
/// when the choice is kept (a [`Commit`](PickerStage::Commit)) and when it is put back
/// ([`Revert`](PickerStage::Revert)); see [`RenderScalePicker::take_request`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderScaleRequest {
    pub stage: PickerStage,
    pub settings: RenderScaleSettings,
    pub plan: RenderScalePlan,
}

/// Four-selector render scale configurator + live plan readout matching
/// `Horizon.UI.Components.RenderScalePicker`.
#[derive(Clone, Debug)]
pub struct RenderScalePicker {
    settings: RenderScaleSettings,
    original_settings: RenderScaleSettings,
    output_size: [u32; 2],
    upscalers: Vec<Upscaler>,
    pub scale: Selector,
    pub upscaler: Selector,
    pub sharpness: Selector,
    pub composition: Selector,
    pub enabled: bool,
    focused_part: usize, // 0..4
    pending: Option<RenderScaleRequest>,
}

impl Default for RenderScalePicker {
    fn default() -> Self {
        Self::new(RenderScaleSettings::default(), [1600, 900])
    }
}

impl RenderScalePicker {
    pub fn new(settings: RenderScaleSettings, output_size: [u32; 2]) -> Self {
        let settings = settings.sanitized();
        let mut picker = Self {
            settings,
            original_settings: settings,
            output_size: [output_size[0].max(1), output_size[1].max(1)],
            upscalers: Upscaler::BUILT_IN.to_vec(),
            scale: Selector::new(SCALE_LABELS.iter().copied()),
            upscaler: Selector::default(),
            sharpness: Selector::new(SHARPNESS_LABELS.iter().copied()),
            composition: Selector::new(COMPOSITION_LABELS.iter().copied()),
            enabled: true,
            focused_part: 0,
            pending: None,
        };
        picker.sync_selectors_from_settings();
        picker
    }

    pub fn settings(&self) -> RenderScaleSettings {
        self.settings
    }

    /// The names of the [`Action::Custom`] a picker emits when it has a request for the app, one per
    /// [`PickerStage`]: `render_scale.preview`, `render_scale.commit` and `render_scale.revert`.
    #[must_use]
    pub fn request_action(stage: PickerStage) -> &'static str {
        match stage {
            PickerStage::Preview => "render_scale.preview",
            PickerStage::Commit => "render_scale.commit",
            PickerStage::Revert => "render_scale.revert",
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

    /// What the picker has asked of the app since it was last taken, the latest of it. The request is
    /// planned for [`output_size`](Self::output_size).
    #[must_use]
    pub fn pending_request(&self) -> Option<&RenderScaleRequest> {
        self.pending.as_ref()
    }

    /// Takes the request the picker made last, for the app to carry out. A host that gets the
    /// `render_scale.*` actions from [`Ui::drain_actions`](crate::Ui::drain_actions) uses
    /// [`route_picker_action`](super::route_picker_action) instead of calling this itself.
    pub fn take_request(&mut self) -> Option<RenderScaleRequest> {
        let mut request = self.pending.take()?;
        request.plan = self.plan();
        Some(request)
    }

    /// Asks the app for what the picker says now, as [`RenderScaleRequest`]s do, without the person
    /// having touched it (the app starts out at the settings it has).
    pub fn request(&mut self, stage: PickerStage) -> RenderScaleRequest {
        let request = RenderScaleRequest {
            stage,
            settings: self.settings,
            plan: self.plan(),
        };
        self.pending = Some(request);
        request
    }

    fn signal(&mut self, ctx: &mut EventCtx, stage: PickerStage) {
        self.request(stage);
        ctx.emit(Action::Custom(Self::request_action(stage).into()));
    }

    pub fn set_settings(&mut self, settings: RenderScaleSettings) {
        self.settings = settings.sanitized();
        self.sync_selectors_from_settings();
    }

    pub fn output_size(&self) -> [u32; 2] {
        self.output_size
    }

    pub fn set_output_size(&mut self, output_size: [u32; 2]) {
        self.output_size = [output_size[0].max(1), output_size[1].max(1)];
    }

    pub fn plan(&self) -> RenderScalePlan {
        RenderScalePlan::compute(self.settings, self.output_size)
    }

    pub fn readout(&self) -> String {
        self.plan().describe(self.settings.short_edge)
    }

    pub fn set_text_scale(&mut self, scale: f32) {
        self.scale.text_scale = scale;
        self.upscaler.text_scale = scale;
        self.sharpness.text_scale = scale;
        self.composition.text_scale = scale;
    }

    pub fn commit(&mut self) {
        self.original_settings = self.settings;
        self.scale.commit();
        self.upscaler.commit();
        self.sharpness.commit();
        self.composition.commit();
    }

    pub fn revert(&mut self) -> bool {
        if self.settings != self.original_settings {
            self.settings = self.original_settings;
            self.sync_selectors_from_settings();
            true
        } else {
            false
        }
    }

    fn sync_selectors_from_settings(&mut self) {
        let s = self.settings.sanitized();
        let mut scale_opts: Vec<String> = SCALE_LABELS.iter().map(|&l| l.to_owned()).collect();
        scale_opts[0] = format!("Auto {}p", s.short_edge);
        self.scale.set_options(scale_opts);

        let scale_idx = match s.policy {
            RenderScalePolicy::Automatic | RenderScalePolicy::Density => 0,
            RenderScalePolicy::Native => 1,
            RenderScalePolicy::Manual => nearest_index(SCALE_VALUES, s.scale, 2),
        };
        self.scale.set_index(scale_idx);

        self.upscalers = Upscaler::BUILT_IN.to_vec();
        if s.has_custom_upscaler {
            self.upscalers.push(Upscaler::Custom);
        }
        let up_names: Vec<&str> = self.upscalers.iter().map(|u| u.name()).collect();
        self.upscaler.set_options(up_names);
        let up_idx = self
            .upscalers
            .iter()
            .position(|&u| u == s.upscaler)
            .unwrap_or(0);
        self.upscaler.set_index(up_idx);

        self.sharpness
            .set_index(nearest_index(SHARPNESS_VALUES, s.sharpness, 0));
        self.composition
            .set_index(usize::from(s.composition == RenderComposition::WholeFrame));
    }

    fn apply_selectors_to_settings(&mut self) {
        let mut next = self.settings;
        let at = self.scale.index().min(SCALE_VALUES.len() - 1);
        match at {
            0 => next.policy = RenderScalePolicy::Automatic,
            1 => {
                next.policy = RenderScalePolicy::Native;
                next.scale = 1.0;
            }
            _ => {
                next.policy = RenderScalePolicy::Manual;
                next.scale = SCALE_VALUES[at];
            }
        }
        if let Some(&up) = self.upscalers.get(self.upscaler.index()) {
            next.upscaler = up;
        }
        if let Some(&sh) = SHARPNESS_VALUES.get(self.sharpness.index()) {
            next.sharpness = sh;
        }
        next.composition = if self.composition.index() == 1 {
            RenderComposition::WholeFrame
        } else {
            RenderComposition::NativeOverlay
        };
        self.settings = next.sanitized();
    }

    fn layout_rects(&self, bounds: Rect) -> ([Rect; 4], Rect) {
        let row_h = (bounds.height - READOUT_H - ROW_GAP).max(26.0);
        let weights = [150.0, 150.0, 200.0, 200.0];
        let total_weight: f32 = weights.iter().sum();
        let usable = (bounds.width - GAP * 3.0).max(40.0);

        let mut x = bounds.x;
        let mut rects = [Rect::ZERO; 4];
        for (i, w) in weights.iter().enumerate() {
            let width = if i == 3 {
                (bounds.right() - x).max(16.0)
            } else {
                (usable * (w / total_weight)).max(16.0)
            };
            rects[i] = Rect::new(x, bounds.y, width, row_h);
            x += width + GAP;
        }
        let readout = Rect::new(
            bounds.x,
            bounds.y + row_h + ROW_GAP,
            bounds.width,
            READOUT_H,
        );
        (rects, readout)
    }

    fn selector_mut(&mut self, index: usize) -> &mut Selector {
        match index {
            0 => &mut self.scale,
            1 => &mut self.upscaler,
            2 => &mut self.sharpness,
            _ => &mut self.composition,
        }
    }
}

impl Widget for RenderScalePicker {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let h = self.scale.measure(font, available).y;
        Vec2::new(700.0 + GAP * 3.0, h + ROW_GAP + READOUT_H)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let active = self.enabled && ctx.enabled;
        let (rects, readout_rect) = self.layout_rects(ctx.bounds);
        let parts = [
            &self.scale,
            &self.upscaler,
            &self.sharpness,
            &self.composition,
        ];
        for (i, (part, rect)) in parts.into_iter().zip(rects).enumerate() {
            part.paint_in(
                ctx.canvas,
                ctx.font,
                ctx.theme,
                rect,
                ctx.focused && self.focused_part == i,
                ctx.hovered,
                ctx.pressed && self.focused_part == i,
                active,
            );
        }

        let summary = self.readout();
        let px = 12.0;
        let ty = readout_rect.y + (readout_rect.height - ctx.font.line_height(px)).max(0.0) * 0.5;
        let color = Tokens::new(*ctx.theme).resolve_ink(InkRole::Muted);
        ctx.canvas.clipped(readout_rect, |c| {
            let _ = c.text(ctx.font, &summary, Vec2::new(readout_rect.x, ty), px, color);
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        let (rects, _) = self.layout_rects(ctx.bounds);

        match &event.event {
            InputEvent::Pointer(p)
                if matches!(
                    p.kind,
                    PointerKind::Mouse | PointerKind::Touch | PointerKind::Pen
                ) =>
            {
                if p.phase == Phase::Down && p.button == MouseButton::Left {
                    if let Some(i) = rects.iter().position(|r| r.contains(p.position)) {
                        self.focused_part = i;
                    }
                }
                let target = rects
                    .iter()
                    .position(|r| r.contains(p.position))
                    .unwrap_or(self.focused_part);
                let rect = rects[target];
                if let SelectorOutcome::Stepped(_) =
                    self.selector_mut(target).handle_event_in(ctx, rect, event)
                {
                    self.apply_selectors_to_settings();
                    ctx.emit(Action::Changed);
                    self.signal(ctx, PickerStage::Preview);
                }
            }
            InputEvent::Scroll(_) => {
                if let Some(i) = rects.iter().position(|r| r.contains(event.mouse)) {
                    if let SelectorOutcome::Stepped(_) =
                        self.selector_mut(i).handle_event_in(ctx, rects[i], event)
                    {
                        self.apply_selectors_to_settings();
                        ctx.emit(Action::Changed);
                        self.signal(ctx, PickerStage::Preview);
                    }
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => match *key {
                Key::Up | Key::PageUp => {
                    ctx.consume();
                    self.focused_part = if self.focused_part == 0 {
                        3
                    } else {
                        self.focused_part - 1
                    };
                }
                Key::Down | Key::PageDown => {
                    ctx.consume();
                    self.focused_part = (self.focused_part + 1) % 4;
                }
                // Tab steps through the four selectors, and past the last (or before the first) leaves.
                Key::Tab => {
                    let next = if event.modifiers.shift {
                        self.focused_part.checked_sub(1)
                    } else {
                        Some(self.focused_part + 1).filter(|n| *n < 4)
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
                    ctx.emit(Action::Submitted(self.readout()));
                    self.signal(ctx, PickerStage::Commit);
                }
                _ => {
                    let i = self.focused_part;
                    let rect = rects[i];
                    match self.selector_mut(i).handle_event_in(ctx, rect, event) {
                        SelectorOutcome::Stepped(_) => {
                            self.apply_selectors_to_settings();
                            ctx.emit(Action::Changed);
                            self.signal(ctx, PickerStage::Preview);
                        }
                        SelectorOutcome::Committed => {
                            self.commit();
                            ctx.emit(Action::Submitted(self.readout()));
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
            },
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn wants_tab(&self) -> bool {
        self.enabled
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.enabled {
            return None;
        }
        let (rects, _) = self.layout_rects(bounds);
        rects
            .iter()
            .any(|r| r.contains(point))
            .then_some(Cursor::Pointer)
    }
}

fn nearest_index(values: &[f32], target: f32, start: usize) -> usize {
    let mut best = start.min(values.len().saturating_sub(1));
    for i in (start + 1)..values.len() {
        if (values[i] - target).abs() < (values[best] - target).abs() {
            best = i;
        }
    }
    best
}
