//! The color of a value: a field with its saturation and brightness, a track each for the hue and the opacity, the numbers of it, and
//! the colors that are there already.

use super::{LineInput, LineKeyOutcome, classify_gamut, color_from_hex, color_to_hex, hsv_to_rgb, rgb_to_hsv};
use crate::accessibility::{AccessNode, Role};
use crate::look::{Face, Icon, State, Variant, control, corner, height, line, parts, space, text};
use crate::units::Unit;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, PointerKind};

/// How high a track is, and what the pointer takes above and below it.
const TRACK: f32 = 12.0;
const REACH: f32 = 2.0;
/// Between the field, the tracks and the numbers.
const GAP: f32 = 12.0;
/// How wide the field of a number is.
const NUMBER: f32 = 64.0;
/// A color that is there already.
const SWATCH: f32 = 22.0;
const TITLE: f32 = 18.0;
/// How high the field with the saturation and the brightness is, if there is room for it.
const SHADE: f32 = 150.0;
const LOWEST_SHADE: f32 = 40.0;
/// How far a press of an arrow goes.
const STEP: f32 = 0.04;

/// What of it the pointer or the keyboard is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Part {
    /// Its saturation from left to right, its brightness from below to above.
    #[default]
    Shade,
    Hue,
    Opacity,
    Hex,
    /// The opacity as a number.
    Percent,
    /// How much brighter than white it is.
    Exposure,
    /// The color it had before.
    Before,
    Swatch(usize),
    Brush,
}

impl Part {
    const fn is_typed(self) -> bool {
        matches!(self, Self::Hex | Self::Percent | Self::Exposure)
    }

    const fn is_dragged(self) -> bool {
        matches!(self, Self::Shade | Self::Hue | Self::Opacity)
    }
}

/// Chooses a color. It reports [`Action::Changed`] with every change, so that what has the color shows it at once,
/// [`Action::Submitted`] when somebody is done with it, and [`CANCELLED`](Self::CANCELLED) when it is to be what it was before.
#[derive(Clone, Debug)]
pub struct ColorPicker {
    hue: f32,
    saturation: f32,
    brightness: f32,
    alpha: f32,
    intensity: f32,
    /// What it was before, which a swatch brings back.
    pub original: Option<Color>,
    pub show_alpha: bool,
    /// Whether it can be brighter than white, for a light or for what glows.
    pub show_intensity: bool,
    /// Whether it has its numbers, which can be typed.
    pub show_hex: bool,
    pub enabled: bool,
    /// Colors that are there already, such as those of a scene, below [`swatches_title`](Self::swatches_title).
    pub swatches: Vec<Color>,
    pub swatches_title: String,
    /// Whether there is a button that takes a color from the screen. The host does that when it hears [`PICK`](Self::PICK).
    pub has_brush: bool,
    /// Whether Tab begins again at the end instead of going on to the next control, for one that is alone in a card.
    pub starts_over: bool,
    /// What is typed in the field of `at`.
    typed: LineInput,
    is_typing: bool,
    is_wrong: bool,
    /// Where the keyboard is.
    at: Part,
    held: Option<Part>,
    over: Option<Part>,
    /// The factor of the text size the caller asked for, zero for the usual one.
    text_scale: f32,
}

impl Default for ColorPicker {
    fn default() -> Self {
        Self::new(Color::WHITE)
    }
}

impl ColorPicker {
    /// Somebody wants the color back that it had.
    pub const CANCELLED: &'static str = "color_picker.cancel";
    /// Somebody wants a color from the screen.
    pub const PICK: &'static str = "color_picker.pick";
    pub const DEFAULT_WIDTH: f32 = 276.0;
    pub const MIN_INTENSITY: f32 = 1.0;
    pub const MAX_INTENSITY: f32 = 4.0;

    pub fn new(color: Color) -> Self {
        let mut picker = Self {
            hue: 0.0,
            saturation: 0.0,
            brightness: 1.0,
            alpha: 1.0,
            intensity: Self::MIN_INTENSITY,
            original: None,
            show_alpha: true,
            show_intensity: false,
            show_hex: true,
            enabled: true,
            swatches: Vec::new(),
            swatches_title: String::new(),
            has_brush: false,
            starts_over: false,
            typed: LineInput::new(String::new()),
            is_typing: false,
            is_wrong: false,
            at: Part::Shade,
            held: None,
            over: None,
            text_scale: 0.0,
        };
        picker.set_color(color);
        picker
    }

    /// Set a factor applied to the size of its text, zero for the usual one.
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 { scale } else { 0.0 };
    }

    /// The factor [`Self::set_text_scale`] asked for, zero when it asked for none.
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// The size of a text, never larger than its field.
    fn px(&self, px: f32) -> f32 {
        if self.text_scale > 0.0 { (px * self.text_scale).min(height::BUTTON - space::NEAR) } else { px }
    }

    #[must_use]
    pub fn with_original(mut self, original: Option<Color>) -> Self {
        self.original = original;
        self
    }

    #[must_use]
    pub fn with_alpha(mut self, show_alpha: bool) -> Self {
        self.show_alpha = show_alpha;
        self
    }

    #[must_use]
    pub fn with_intensity(mut self, show_intensity: bool) -> Self {
        self.show_intensity = show_intensity;
        self
    }

    #[must_use]
    pub fn with_hex(mut self, show_hex: bool) -> Self {
        self.show_hex = show_hex;
        self
    }

    /// Colors to take one of, such as "In this scene".
    #[must_use]
    pub fn with_swatches(mut self, title: impl Into<String>, swatches: Vec<Color>) -> Self {
        (self.swatches_title, self.swatches) = (title.into(), swatches);
        self
    }

    /// Each of `colors` once, those that are there most often first. What is seen counts, not how see-through it is.
    #[must_use]
    pub fn most_used(colors: impl IntoIterator<Item = Color>) -> Vec<Color> {
        let mut found: Vec<([u8; 4], Color, usize)> = Vec::new();
        for color in colors {
            let color = color.with_alpha(1.0);
            let key = color.to_rgba8();
            match found.iter_mut().find(|(known, ..)| *known == key) {
                Some((.., times)) => *times += 1,
                None => found.push((key, color, 1)),
            }
        }
        found.sort_by_key(|(.., times)| std::cmp::Reverse(*times));
        found.into_iter().map(|(_, color, _)| color).collect()
    }

    #[must_use]
    pub fn with_brush(mut self) -> Self {
        self.has_brush = true;
        self
    }

    pub fn color(&self) -> Color {
        let [r, g, b] = hsv_to_rgb(self.hue, self.saturation, self.brightness);
        Color::rgba(r * self.intensity, g * self.intensity, b * self.intensity, self.alpha)
    }

    pub fn set_color(&mut self, color: Color) {
        let now = self.color();
        let apart = (color.r - now.r).powi(2) + (color.g - now.g).powi(2) + (color.b - now.b).powi(2) + (color.a - now.a).powi(2);
        if apart >= 1e-7 {
            let peak = color.r.max(color.g).max(color.b);
            let (r, g, b) = if peak.is_finite() && peak > 1.001 {
                self.intensity = peak.clamp(Self::MIN_INTENSITY, Self::MAX_INTENSITY);
                (color.r / peak, color.g / peak, color.b / peak)
            } else {
                self.intensity = Self::MIN_INTENSITY;
                (color.r, color.g, color.b)
            };
            let (h, s, v) = rgb_to_hsv(r, g, b);
            // Grey has no hue, so the one it had stays for when there is some saturation again.
            if s > 0.0 && v > 0.0 {
                self.hue = h;
            }
            (self.saturation, self.brightness, self.alpha) = (s, v, color.a.clamp(0.0, 1.0));
        }
        self.stop_typing();
    }

    pub fn hue(&self) -> f32 {
        self.hue
    }

    pub fn saturation(&self) -> f32 {
        self.saturation
    }

    pub fn brightness(&self) -> f32 {
        self.brightness
    }

    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    pub fn intensity(&self) -> f32 {
        self.intensity
    }

    pub fn set_intensity(&mut self, intensity: f32) {
        self.intensity = if intensity.is_finite() { intensity.clamp(Self::MIN_INTENSITY, Self::MAX_INTENSITY) } else { Self::MIN_INTENSITY };
    }

    /// How much brighter than white it is, in stops.
    fn exposure(&self) -> f32 {
        self.intensity.log2()
    }

    pub fn hex(&self) -> String {
        color_to_hex(self.color())
    }

    /// What stands in the field of the code.
    pub fn hex_text(&self) -> String {
        if self.is_hex_focused() { self.typed.text.clone() } else { self.hex() }
    }

    pub fn set_hex(&mut self, text: &str) -> bool {
        let color = color_from_hex(text);
        if let Some(color) = color {
            self.set_color(color);
        }
        self.is_wrong = color.is_none();
        !self.is_wrong
    }

    pub fn is_dragging(&self) -> bool {
        self.held.is_some_and(Part::is_dragged)
    }

    pub fn is_hex_focused(&self) -> bool {
        self.is_typing && self.at == Part::Hex
    }

    pub fn is_hex_invalid(&self) -> bool {
        self.is_wrong
    }

    pub fn gamut_label(&self) -> &'static str {
        classify_gamut(self.color())
    }

    /// What of a color is seen is as dark as it is drawn, so white stays white and only the number says that it is brighter.
    fn solid(&self) -> Color {
        let [r, g, b] = hsv_to_rgb(self.hue, self.saturation, self.brightness);
        Color::rgb(r, g, b)
    }

    fn shows_exposure(&self) -> bool {
        self.show_intensity || self.intensity > 1.001 || self.original.is_some_and(|one| one.r.max(one.g).max(one.b) > 1.001)
    }

    fn has_row_of_swatches(&self) -> bool {
        !self.swatches.is_empty() || self.has_brush || self.original.is_some()
    }

    fn title_height(&self) -> f32 {
        if self.swatches_title.is_empty() { 0.0 } else { TITLE + space::NEAR }
    }

    /// How high all of it is but for the field at the top.
    fn below(&self) -> f32 {
        let mut high = GAP + TRACK;
        if self.show_alpha {
            high += GAP + TRACK;
        }
        if self.show_hex {
            high += GAP + height::BUTTON;
        }
        if self.has_row_of_swatches() {
            high += GAP + self.title_height() + SWATCH;
        }
        high
    }

    /// The field with the saturation and the brightness.
    pub fn shade_bounds(&self, bounds: Rect) -> Rect {
        Rect::new(bounds.x, bounds.y, bounds.width.max(LOWEST_SHADE), (bounds.height - self.below()).max(LOWEST_SHADE))
    }

    pub fn hue_bounds(&self, bounds: Rect) -> Rect {
        let shade = self.shade_bounds(bounds);
        Rect::new(shade.x, shade.bottom() + GAP, shade.width, TRACK)
    }

    /// The track of the opacity (`None` when it is hidden).
    pub fn alpha_bounds(&self, bounds: Rect) -> Option<Rect> {
        let hue = self.hue_bounds(bounds);
        self.show_alpha.then(|| Rect::new(hue.x, hue.bottom() + GAP, hue.width, TRACK))
    }

    fn numbers(&self, bounds: Rect) -> Option<Rect> {
        let above = self.alpha_bounds(bounds).unwrap_or_else(|| self.hue_bounds(bounds));
        self.show_hex.then(|| Rect::new(above.x, above.bottom() + GAP, above.width, height::BUTTON))
    }

    /// The field of the code (`None` without the numbers).
    pub fn hex_bounds(&self, bounds: Rect) -> Option<Rect> {
        let row = self.numbers(bounds)?;
        let others = u8::from(self.show_alpha) + u8::from(self.shows_exposure());
        Some(Rect { width: (row.width - f32::from(others) * (NUMBER + space::NEAR)).max(NUMBER), ..row })
    }

    /// The swatch with the color it had before (`None` without one).
    pub fn original_bounds(&self, bounds: Rect) -> Option<Rect> {
        self.place(bounds, Part::Before)
    }

    /// How many swatches there is room for beside the color it had and the brush.
    fn swatches_in(&self, wide: f32) -> usize {
        let taken = (f32::from(u8::from(self.original.is_some())) + f32::from(u8::from(self.has_brush))) * (SWATCH + space::NEAR);
        let room = ((wide - taken + space::NEAR) / (SWATCH + space::NEAR)).max(0.0) as usize;
        self.swatches.len().min(room)
    }

    fn place(&self, bounds: Rect, part: Part) -> Option<Rect> {
        let swatch = |at: f32| {
            let row = Rect::new(bounds.x, bounds.bottom() - SWATCH, bounds.width, SWATCH);
            Rect::new(row.x + at * (SWATCH + space::NEAR), row.y, SWATCH, SWATCH)
        };
        let before = f32::from(u8::from(self.original.is_some()));
        match part {
            Part::Shade => Some(self.shade_bounds(bounds)),
            Part::Hue => Some(self.hue_bounds(bounds)),
            Part::Opacity => self.alpha_bounds(bounds),
            Part::Hex => self.hex_bounds(bounds),
            Part::Percent => {
                let hex = self.hex_bounds(bounds)?;
                self.show_alpha.then(|| Rect::new(hex.right() + space::NEAR, hex.y, NUMBER, hex.height))
            }
            Part::Exposure => {
                let hex = self.hex_bounds(bounds)?;
                let after = if self.show_alpha { NUMBER + space::NEAR } else { 0.0 };
                self.shows_exposure().then(|| Rect::new(hex.right() + space::NEAR + after, hex.y, NUMBER, hex.height))
            }
            Part::Before => self.original.map(|_| swatch(0.0)),
            Part::Swatch(at) => (at < self.swatches_in(bounds.width)).then(|| swatch(before + at as f32)),
            Part::Brush => self.has_brush.then(|| Rect { x: bounds.right() - SWATCH, ..swatch(0.0) }),
        }
    }

    /// Its parts in the order that Tab goes through them.
    fn parts(&self, wide: f32) -> impl Iterator<Item = Part> + use<> {
        let there = [
            (Part::Shade, true),
            (Part::Hue, true),
            (Part::Opacity, self.show_alpha),
            (Part::Hex, self.show_hex),
            (Part::Percent, self.show_hex && self.show_alpha),
            (Part::Exposure, self.show_hex && self.shows_exposure()),
            (Part::Before, self.original.is_some()),
        ];
        let swatches = (0..self.swatches_in(wide)).map(Part::Swatch);
        there.into_iter().filter(|(_, is_there)| *is_there).map(|(part, _)| part).chain(swatches).chain(self.has_brush.then_some(Part::Brush))
    }

    fn part_at(&self, bounds: Rect, point: Vec2) -> Option<Part> {
        self.parts(bounds.width).find(|part| {
            let reach = if matches!(part, Part::Hue | Part::Opacity) { REACH } else { 0.0 };
            self.place(bounds, *part).is_some_and(|place| place.expand(reach).contains(point))
        })
    }

    /// Goes on to the next part, or back. Returns false at the end, where the next control is to have the keyboard.
    pub(super) fn step(&mut self, backward: bool, wide: f32) -> bool {
        // The colors below are one stop, the arrows go from one to the next.
        let stops: Vec<_> = self.parts(wide).filter(|part| !matches!(part, Part::Swatch(at) if *at > 0)).collect();
        let now = if matches!(self.at, Part::Swatch(_)) { Part::Swatch(0) } else { self.at };
        let at = stops.iter().position(|part| *part == now).unwrap_or(0);
        let next = if backward { at.checked_sub(1) } else { Some(at + 1) };
        let over = self.starts_over.then(|| if backward { stops.last() } else { stops.first() }).flatten();
        let next = next.and_then(|next| stops.get(next)).or(over).copied();
        self.stop_typing();
        if let Some(next) = next {
            self.go_to(next);
        }
        next.is_some()
    }

    fn go_to(&mut self, part: Part) {
        self.stop_typing();
        self.at = part;
        if part.is_typed() {
            self.typed.set_text(self.said(part));
            self.typed.select_all();
            self.is_typing = true;
        }
    }

    pub(super) fn stop_typing(&mut self) {
        (self.is_typing, self.is_wrong) = (false, false);
    }

    /// Where the caret is while somebody types.
    pub(super) fn ime_area(&self, bounds: Rect, font: &Font) -> Option<Rect> {
        let place = self.place(bounds, self.at).filter(|_| self.is_typing)?;
        Some(self.typed.caret_rect(place, font, self.px(text::NAME)))
    }

    /// What a field says while nobody types in it.
    fn said(&self, part: Part) -> String {
        match part {
            Part::Percent => Unit::PERCENT.say(f64::from(self.alpha)),
            Part::Exposure => format!("{:.1}", self.exposure()),
            _ => self.hex(),
        }
    }

    fn read(&mut self) -> bool {
        let typed = self.typed.text.trim();
        let number = || typed.trim_end_matches("EV").trim().parse::<f32>().ok().filter(|number| number.is_finite());
        match self.at {
            Part::Percent => {
                let Some(share) = Unit::PERCENT.number(typed) else { return false };
                self.alpha = (share as f32).clamp(0.0, 1.0);
            }
            Part::Exposure => {
                let Some(stops) = number() else { return false };
                self.set_intensity(stops.exp2());
            }
            _ => {
                let Some(color) = color_from_hex(typed) else { return false };
                // Its text stays as it is typed.
                let (at, typed) = (self.at, std::mem::take(&mut self.typed));
                self.set_color(color);
                (self.at, self.typed, self.is_typing) = (at, typed, true);
            }
        }
        true
    }

    fn drag(&mut self, bounds: Rect, point: Vec2) -> bool {
        let before = (self.color(), self.hue);
        let Some(part) = self.held.filter(|part| part.is_dragged()) else { return false };
        let Some(place) = self.place(bounds, part) else { return false };
        match part {
            Part::Shade => {
                self.saturation = ((point.x - place.x) / place.width.max(1.0)).clamp(0.0, 1.0);
                self.brightness = (1.0 - (point.y - place.y) / place.height.max(1.0)).clamp(0.0, 1.0);
            }
            Part::Hue => self.hue = parts::share_at(place, point.x).min(0.999),
            _ => self.alpha = parts::share_at(place, point.x),
        }
        before != (self.color(), self.hue)
    }

    /// What a swatch, the code before or the brush does.
    fn press(&mut self, ctx: &mut EventCtx, part: Part) {
        let color = match part {
            Part::Before => self.original,
            Part::Swatch(at) => self.swatches.get(at).copied(),
            Part::Brush => {
                ctx.emit(Action::Custom(Self::PICK.to_owned()));
                None
            }
            _ => None,
        };
        if let Some(color) = color {
            // How see-through it is isn't what somebody means who takes the color of something else.
            let alpha = if part == Part::Before { color.a } else { self.alpha };
            self.set_color(color.with_alpha(alpha));
            ctx.emit(Action::Changed);
        }
    }

    /// An arrow on what has the keyboard. `by` is one step to the right or up.
    fn arrow(&mut self, key: Key, event: &Event, wide: f32) -> bool {
        let is_up = matches!(key, Key::Up | Key::Right);
        let by = if is_up { STEP } else { -STEP };
        let upright = matches!(key, Key::Up | Key::Down);
        match self.at {
            Part::Shade if event.modifiers.shift && !upright => self.hue = (self.hue + by).rem_euclid(1.0).min(0.999),
            Part::Shade if event.modifiers.alt && !upright && self.show_alpha => self.alpha = (self.alpha + by).clamp(0.0, 1.0),
            Part::Shade if upright => self.brightness = (self.brightness + by).clamp(0.0, 1.0),
            Part::Shade => self.saturation = (self.saturation + by).clamp(0.0, 1.0),
            Part::Hue => self.hue = (self.hue + by * 0.25).rem_euclid(1.0).min(0.999),
            Part::Opacity => self.alpha = (self.alpha + by * 0.25).clamp(0.0, 1.0),
            Part::Percent if upright => self.alpha = (self.alpha + by * 0.25).clamp(0.0, 1.0),
            Part::Exposure if upright => self.set_intensity((self.exposure() + by * 2.5).exp2()),
            Part::Swatch(at) if !upright => {
                let last = self.swatches_in(wide).saturating_sub(1);
                self.at = Part::Swatch(if is_up { (at + 1).min(last) } else { at.saturating_sub(1) });
                return false;
            }
            _ => return false,
        }
        if self.is_typing {
            self.go_to(self.at);
        }
        true
    }

    fn typing(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let part = self.at;
        let takes = |letter: char| match part {
            Part::Hex => letter == '#' || letter.is_ascii_hexdigit(),
            _ => letter.is_ascii_digit() || matches!(letter, '.' | ',' | '-' | ' ' | '%' | 'E' | 'V'),
        };
        match self.typed.handle_event(ctx, event, takes) {
            LineKeyOutcome::Edited => {
                self.is_wrong = !self.read() && !self.typed.text.trim().is_empty();
                if !self.is_wrong {
                    ctx.emit(Action::Changed);
                }
            }
            LineKeyOutcome::Submitted => {
                self.is_wrong = !self.read();
                if !self.is_wrong {
                    ctx.emit(Action::Submitted(self.hex()));
                }
            }
            LineKeyOutcome::Cancelled => self.stop_typing(),
            LineKeyOutcome::None => return matches!(event.event, InputEvent::Text(_) | InputEvent::Paste(_)),
            LineKeyOutcome::Moved | LineKeyOutcome::Composing | LineKeyOutcome::Copied => {}
        }
        true
    }

    fn key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) -> bool {
        let held = event.modifiers;
        let wide = ctx.bounds.width;
        match key {
            Key::Tab if !held.primary() && !held.alt => return self.step(held.shift, wide),
            Key::Up | Key::Down | Key::Left | Key::Right if !(self.is_typing && matches!(key, Key::Left | Key::Right)) => {
                if self.arrow(key, event, wide) {
                    ctx.emit(Action::Changed);
                }
            }
            _ if self.is_typing => return self.typing(ctx, event),
            Key::H if self.show_hex && !held.primary() && !held.alt => self.go_to(Part::Hex),
            Key::Space if !self.at.is_dragged() => self.press(ctx, self.at),
            Key::Enter | Key::KeypadEnter if self.at == Part::Brush => self.press(ctx, Part::Brush),
            Key::Enter | Key::KeypadEnter => {
                self.press(ctx, self.at);
                ctx.emit(Action::Submitted(self.hex()));
            }
            Key::Escape => ctx.emit(Action::Custom(Self::CANCELLED.to_owned())),
            _ => return false,
        }
        true
    }

    fn paint_field(&self, ctx: &mut Paint<'_>, place: Rect, part: Part) {
        let t = ctx.theme;
        if self.is_typing && self.at == part {
            let px = self.px(text::NAME);
            self.typed.clone().paint(ctx.canvas, ctx.font, t, place, px, ctx.focused, self.is_wrong);
            return;
        }
        parts::field(ctx.canvas, t, place, true, State::over(self.over == Some(part)));
        let room = Rect::new(place.x + space::INNER, place.y, place.width - space::INNER * 2.0, place.height);
        let said = self.said(part);
        match part {
            Part::Percent => parts::number(ctx.canvas, ctx.font, t, room, &said, "%", t.ink()),
            Part::Exposure => parts::number(ctx.canvas, ctx.font, t, room, &said, "EV", t.ink()),
            _ => {
                parts::word(ctx.canvas, &Font::mono(), room, &said, self.px(text::NAME), t.ink());
            }
        }
    }

    fn tip(&self, part: Part) -> String {
        match part {
            Part::Shade => "Saturation and Brightness".to_owned(),
            Part::Hue => "Hue".to_owned(),
            Part::Opacity | Part::Percent => "Opacity".to_owned(),
            Part::Hex => "Hex Color Code\nTwo digits each for red, green, blue and an optional alpha".to_owned(),
            Part::Exposure => "HDR Intensity\nIn stops of exposure. +1 EV doubles the brightness".to_owned(),
            Part::Before => "Restore Previous Color (Esc)".to_owned(),
            Part::Swatch(at) => self.swatches.get(at).map(|color| color_to_hex(color.with_alpha(1.0))).unwrap_or_default(),
            Part::Brush => "Pick a Color from the Screen".to_owned(),
        }
    }

    fn value(&self, part: Part) -> String {
        let percent = |share: f32| format!("{:.0} %", share * 100.0);
        match part {
            Part::Shade => format!("{}, {}", percent(self.saturation), percent(self.brightness)),
            Part::Hue => format!("{:.0}\u{b0}", self.hue * 360.0),
            Part::Opacity | Part::Percent => percent(self.alpha),
            Part::Hex => self.hex_text(),
            Part::Exposure => format!("{:.1} EV", self.exposure()),
            Part::Before => self.original.map(color_to_hex).unwrap_or_default(),
            Part::Swatch(_) | Part::Brush => String::new(),
        }
    }
}

impl Widget for ColorPicker {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(Self::DEFAULT_WIDTH, SHADE + self.below())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let t = ctx.theme;
        let bounds = ctx.bounds;
        let faded = if self.enabled && ctx.enabled { 1.0 } else { 0.45 };
        ctx.canvas.with_opacity(faded, |canvas| {
            let round = t.radius(corner::BUTTON);
            let shade = self.shade_bounds(bounds);
            let [r, g, b] = hsv_to_rgb(self.hue, 1.0, 1.0);
            canvas.gradient(shade, round, Color::WHITE, Color::rgb(r, g, b), true);
            canvas.gradient(shade, round, Color::TRANSPARENT, Color::BLACK, false);
            let room = shade.expand(-(control::KNOB + line::THIN));
            let at = Vec2::new(shade.x + self.saturation * shade.width, shade.y + (1.0 - self.brightness) * shade.height);
            let at = at.clamp(room.min(), room.max().max(room.min()));
            canvas.stroke_circle(at, control::KNOB + line::THIN, line::THIN, t.shade());
            canvas.stroke_circle(at, control::KNOB, line::MARK, Color::WHITE);

            let hue = self.hue_bounds(bounds);
            // Its ends are red, and between them the six colors run into each other.
            canvas.rounded_rect(hue, TRACK * 0.5, Color::rgb(1.0, 0.0, 0.0));
            let run = Rect::new(hue.x + TRACK * 0.5, hue.y, hue.width - TRACK, hue.height);
            let wide = run.width / 6.0;
            for part in 0..6 {
                // They overlap a little, so that no gap shows between them.
                let place = Rect::new(run.x + part as f32 * wide, run.y, wide + if part < 5 { line::THIN } else { 0.0 }, run.height);
                let [from, to] = [part, part + 1].map(|part| hsv_to_rgb((part % 6) as f32 / 6.0, 1.0, 1.0)).map(|[r, g, b]| Color::rgb(r, g, b));
                canvas.gradient(place, 0.0, from, to, true);
            }
            paint_knob(canvas, t, hue, self.hue);

            if let Some(alpha) = self.alpha_bounds(bounds) {
                let solid = self.solid();
                paint_checker(canvas, alpha, TRACK * 0.5);
                canvas.gradient(alpha, TRACK * 0.5, solid.with_alpha(0.0), solid, true);
                paint_knob(canvas, t, alpha, self.alpha);
            }
        });
        for part in [Part::Hex, Part::Percent, Part::Exposure] {
            if let Some(place) = self.place(bounds, part) {
                self.paint_field(ctx, place, part);
            }
        }
        if !self.swatches_title.is_empty() && self.has_row_of_swatches() {
            let place = Rect::new(bounds.x, bounds.bottom() - SWATCH - space::NEAR - TITLE, bounds.width, TITLE);
            parts::word(ctx.canvas, ctx.font, place, &self.swatches_title, self.px(text::SIDE), t.quiet());
        }
        let before = self.original.map(|color| (Part::Before, color));
        let swatches = self.swatches.iter().enumerate().map(|(at, color)| (Part::Swatch(at), color.with_alpha(1.0)));
        for (part, color) in before.into_iter().chain(swatches) {
            let Some(place) = self.place(bounds, part) else { continue };
            if color.a < 1.0 {
                paint_checker(ctx.canvas, place, corner::FIELD);
            }
            ctx.canvas.rounded_rect(place, t.radius(corner::FIELD), color);
            let ink = if self.over == Some(part) { t.ink() } else { t.line() };
            ctx.canvas.stroke_rect(place, t.radius(corner::FIELD), line::THIN, ink);
        }
        if let Some(place) = self.place(bounds, Part::Brush) {
            let state = State::over(self.over == Some(Part::Brush));
            parts::button(ctx.canvas, ctx.font, t, place, Face::icon(Icon::BRUSH), Variant::Ghost, state);
        }
        if ctx.focus_visible()
            && self.enabled
            && ctx.enabled
            && !self.is_typing
            && let Some(place) = self.place(bounds, self.at)
        {
            parts::ring(ctx.canvas, t, place, t.radius(corner::BUTTON).min(place.height * 0.5));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        let bounds = ctx.bounds;
        let took_it = match &event.event {
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Down if pointer.button == MouseButton::Left || pointer.kind != PointerKind::Mouse => {
                    let Some(part) = self.part_at(bounds, pointer.position) else { return };
                    if part.is_typed() {
                        if !(self.is_typing && self.at == part) {
                            self.go_to(part);
                        }
                        let place = self.place(bounds, part).unwrap_or(bounds);
                        self.typed.handle_pointer_down(place, pointer.position, &ctx.font, self.px(text::NAME));
                    } else {
                        self.stop_typing();
                        self.at = part;
                    }
                    self.held = Some(part);
                    ctx.focus();
                    // So that it hears when the button is let go outside of it too.
                    ctx.capture();
                    if part.is_dragged() {
                        if self.drag(bounds, pointer.position) {
                            ctx.emit(Action::Changed);
                        }
                    } else {
                        self.press(ctx, part);
                    }
                    true
                }
                Phase::Move => {
                    let over = self.part_at(bounds, pointer.position);
                    if self.over != over {
                        self.over = over;
                        ctx.redraw();
                    }
                    if self.drag(bounds, pointer.position) {
                        ctx.emit(Action::Changed);
                    }
                    self.is_dragging()
                }
                Phase::Up | Phase::Cancel => {
                    let was_held = self.held.take().is_some();
                    if was_held {
                        ctx.release();
                    }
                    was_held
                }
                Phase::Down => false,
            },
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } => self.is_typing && self.typing(ctx, event),
            InputEvent::Key { key, down: true, .. } => self.key(ctx, *key, event),
            _ => false,
        };
        if took_it {
            ctx.redraw();
            ctx.consume();
        }
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn wants_tab(&self) -> bool {
        self.enabled
    }

    fn focus_entered(&mut self, reverse: bool) {
        let last = if reverse { self.parts(Self::DEFAULT_WIDTH).filter(|part| !matches!(part, Part::Swatch(at) if *at > 0)).last() } else { None };
        self.go_to(last.unwrap_or_default());
    }

    fn accepts_text(&self) -> bool {
        self.enabled && self.is_typing
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.enabled {
            return None;
        }
        let part = self.held.or_else(|| self.part_at(bounds, point))?;
        Some(match part {
            Part::Shade => Cursor::Crosshair,
            Part::Hue | Part::Opacity if self.held.is_some() => Cursor::Grabbing,
            Part::Hue | Part::Opacity => Cursor::Grab,
            Part::Hex | Part::Percent | Part::Exposure => Cursor::Text,
            Part::Before | Part::Swatch(_) | Part::Brush => Cursor::Pointer,
        })
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        self.part_at(bounds, point).filter(|_| self.held.is_none()).map(|part| self.tip(part))
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let parts = self.parts(bounds.width).filter_map(|part| {
            let role = match part {
                Part::Shade | Part::Hue | Part::Opacity => Role::Slider,
                Part::Hex => Role::TextInput,
                Part::Percent | Part::Exposure => Role::SpinButton,
                Part::Before | Part::Swatch(_) | Part::Brush => Role::Button,
            };
            let tip = self.tip(part);
            let said = crate::tip::Said::of(&tip);
            let mut node = AccessNode::new(role, said.name, self.place(bounds, part)?);
            node = node.with_value(self.value(part)).describing(said.rest()).with_keys(said.keys);
            node.is_focused = self.at == part;
            Some(node)
        });
        Some(AccessNode::new(Role::Group, "Color", bounds).with_value(self.hex()).with_children(parts).disabled(!self.enabled))
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.focused && self.is_typing {
            self.stop_typing();
            ctx.redraw();
        }
        if let Some(area) = self.ime_area(ctx.bounds, &ctx.font) {
            ctx.set_ime_area(area);
        }
    }
}

/// What is held of a track at `share` of its width.
fn paint_knob(canvas: &mut Canvas, t: &Theme, track: Rect, share: f32) {
    let at = Vec2::new(parts::slider_x(track, share), track.center().y);
    canvas.circle(at, control::KNOB + line::THIN, t.shade());
    canvas.circle(at, control::KNOB, Color::WHITE);
}

/// The ground of something that can be seen through. Its corners stay plain, since a square has none that are round.
fn paint_checker(canvas: &mut Canvas, area: Rect, round: f32) {
    const CELL: f32 = 5.0;
    let (light, dark) = (Color::rgb(0.53, 0.53, 0.53), Color::rgb(0.33, 0.33, 0.33));
    canvas.rounded_rect(area, round, dark);
    let inside = Rect::new(area.x + round, area.y, area.width - round * 2.0, area.height);
    let columns = (inside.width / CELL).ceil().max(0.0) as usize;
    for row in 0..(inside.height / CELL).ceil() as usize {
        for column in (row % 2..columns).step_by(2) {
            let at = inside.min() + Vec2::new(column as f32, row as f32) * CELL;
            let size = (inside.max() - at).min(Vec2::splat(CELL));
            canvas.fill_rect(Rect::from_min_size(at, size), light);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_input::InputState;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 276.0, 340.0);

    struct Shown {
        ui: crate::Ui,
        id: crate::WidgetId,
        input: InputState,
    }

    impl Shown {
        fn new(picker: ColorPicker) -> Self {
            let mut ui = crate::Ui::new();
            let id = ui.add(picker);
            ui.style_mut(id).expect("a style").fill = horizon_layout::Fill::Both;
            let mut shown = Self { ui, id, input: InputState::default() };
            shown.frame();
            shown.ui.set_keyboard_focus(Some(id));
            shown.frame();
            shown
        }

        fn frame(&mut self) -> Vec<Action> {
            self.ui.update(&self.input, BOUNDS, 0.01);
            self.input.end_frame();
            self.ui.drain_actions().into_iter().map(|(_, action)| action).collect()
        }

        fn key(&mut self, key: Key) -> Vec<Action> {
            self.input.push(InputEvent::key(key, true));
            self.input.push(InputEvent::key(key, false));
            self.frame()
        }

        fn write(&mut self, text: &str) -> Vec<Action> {
            self.input.push(InputEvent::Text(text.into()));
            self.frame()
        }

        fn press(&mut self, part: Part) -> Vec<Action> {
            let at = self.picker().place(BOUNDS, part).expect("it is there").center();
            self.input.push(InputEvent::moved(at));
            self.input.push(InputEvent::mouse(MouseButton::Left, true, at));
            self.input.push(InputEvent::mouse(MouseButton::Left, false, at));
            self.frame()
        }

        fn picker(&self) -> &ColorPicker {
            self.ui.get::<ColorPicker>(self.id).expect("the picker")
        }
    }

    fn full() -> ColorPicker {
        let orange = Color::rgb8(0xD9, 0x7F, 0x35);
        let scene = vec![Color::rgb8(0x7D, 0xA0, 0xC9), Color::rgb8(0x3E, 0x5A, 0x43)];
        ColorPicker::new(orange).with_original(Some(orange)).with_intensity(true).with_swatches("Colors in This Scene", scene).with_brush()
    }

    #[test]
    fn tab_goes_through_all_of_it_and_then_on() {
        let mut shown = Shown::new(full());
        let mut stops = vec![shown.picker().at];
        for _ in 0..8 {
            shown.key(Key::Tab);
            stops.push(shown.picker().at);
        }
        use Part::{Before, Brush, Exposure, Hex, Hue, Opacity, Percent, Shade, Swatch};
        assert_eq!(stops, [Shade, Hue, Opacity, Hex, Percent, Exposure, Before, Swatch(0), Brush]);
        shown.key(Key::Right);
        assert_eq!(shown.picker().at, Brush, "an arrow does nothing on a button");
        let picker = shown.ui.get_mut::<ColorPicker>(shown.id).expect("the picker");
        assert!(!picker.step(false, 276.0), "the next control is on");
        picker.starts_over = true;
        assert!(picker.step(false, 276.0) && picker.at == Shade);
        assert!(picker.step(true, 276.0) && picker.at == Brush);
    }

    #[test]
    fn a_number_is_typed_with_its_unit_or_without() {
        let mut shown = Shown::new(full());
        shown.press(Part::Percent);
        // By Tab all of it is chosen, so what is typed takes its place.
        shown.key(Key::Tab);
        assert_eq!(shown.picker().at, Part::Exposure);
        assert!(shown.write("1.5 EV").contains(&Action::Changed));
        assert!((shown.picker().intensity() - 2.828).abs() < 0.01);
        shown.write("x");
        assert!((shown.picker().intensity() - 2.828).abs() < 0.01);
        shown.key(Key::Up);
        assert_eq!(shown.picker().said(Part::Exposure), "1.6");

        let mut picker = full();
        picker.go_to(Part::Percent);
        for (typed, share) in [("40 %", 0.4), ("7", 0.07), ("300", 1.0)] {
            picker.typed.set_text(typed);
            assert!(picker.read() && (picker.alpha() - share).abs() < 1e-4, "{typed}");
        }
        picker.typed.set_text("much");
        assert!(!picker.read());
    }

    #[test]
    fn a_swatch_gives_its_color_and_leaves_how_see_through_it_is() {
        let mut shown = Shown::new(full());
        let half = shown.picker().color().with_alpha(0.5);
        shown.ui.get_mut::<ColorPicker>(shown.id).expect("the picker").set_color(half);
        assert_eq!(shown.press(Part::Swatch(1)), [Action::Changed]);
        assert_eq!(shown.picker().color().to_rgba8(), Color::rgb8(0x3E, 0x5A, 0x43).with_alpha(0.5).to_rgba8());
        shown.press(Part::Before);
        assert_eq!(shown.picker().color().to_rgba8(), Color::rgb8(0xD9, 0x7F, 0x35).to_rgba8());
        assert_eq!(shown.press(Part::Brush), [Action::Custom(ColorPicker::PICK.to_owned())]);
        assert_eq!(shown.key(Key::Escape), [Action::Custom(ColorPicker::CANCELLED.to_owned())]);
    }

    #[test]
    fn a_narrow_one_has_as_many_swatches_as_it_has_room_for() {
        let picker = ColorPicker { swatches: vec![Color::WHITE; 40], ..full() };
        for wide in [60.0, 120.0, 276.0, 500.0] {
            let bounds = Rect { width: wide, ..BOUNDS };
            let brush = picker.place(bounds, Part::Brush).expect("a brush");
            let last = picker.parts(wide).filter(|part| matches!(part, Part::Swatch(_))).last();
            if let Some(place) = last.and_then(|last| picker.place(bounds, last)) {
                assert!(place.right() <= brush.x, "{wide}");
            }
        }
        assert!(picker.swatches_in(276.0) >= 7);
    }

    #[test]
    fn colors_that_are_there_are_offered_once() {
        let [sand, moss] = [Color::rgb8(0xD9, 0x7F, 0x35), Color::rgb8(0x3E, 0x5A, 0x43)];
        assert_eq!(ColorPicker::most_used([sand, moss, moss.with_alpha(0.5), Color::WHITE]), [moss, sand, Color::WHITE]);
    }

    #[test]
    fn every_part_says_what_it_is() {
        let shown = Shown::new(full());
        let tree = shown.ui.access_tree();
        let picker = &tree[0];
        assert!(picker.nameless().is_empty(), "{:?}", picker.nameless());
        assert_eq!(picker.value, "#D97F35");
        assert_eq!(picker.find(Role::Slider, "Hue").map(|node| node.value.as_str()), Some("27\u{b0}"));
        assert_eq!(picker.find(Role::Button, "Restore Previous Color").map(|node| node.keys.as_str()), Some("Esc"));
    }
}
