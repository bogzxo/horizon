use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{Affine2, Vec2};
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{
    Event, InputEvent, Key, MouseButton, Phase, PointerKind, Scroll, ScrollPhase, ScrollUnit,
};

use horizon_tween::UISpring;

use crate::accessibility::{AccessNode, Role};
use crate::controls::{self, crumbs, paint_crumbs};
use crate::look::{Face, Icon, OFF, State, Variant, corner, files, height, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::skin::renderer::SkinState;
use crate::theme::{Elevation, TextRole};
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Theme, Widget};

const SCRIM_ALPHA: f32 = 0.46;
const DIALOG_DEFAULT_WIDTH: f32 = 540.0;
/// The room around what a dialog says, between its parts and between its buttons.
const DIALOG_PAD: f32 = space::STEP;
const DIALOG_GAP: f32 = space::EDGE;
const BUTTON_GAP: f32 = space::INNER;
/// The narrowest a button of a dialog is, so that a short answer is as easy to hit as a long one.
const BUTTON_W: f32 = 84.0;
/// The key that gives the usual answer, as it stands on its button.
const ENTER: &str = "Enter";
/// The room around code on its ground.
const CODE_PAD: f32 = space::GAP;
const SCROLL_W: f32 = 6.0;
/// A line of a list of facts, and the most of its width that what belongs to the name takes.
const FACT_ROW: f32 = 24.0;
const FACT_SHARE: f32 = 0.6;
/// The sentences of a dialog are a little weaker than its title and its buttons.
const WORDS_STRENGTH: f32 = 0.86;
const SHAKE_DURATION: f32 = 0.34;
// How the card comes and goes, as UIDialog.cs has it: the shade fades in over 0.16 s and a plain card over 0.18 s;
// a sheet, a palette and a popover come on springs; every kind goes out on one
const SCRIM_FADE_TIME: f32 = 0.16;
const CARD_FADE_TIME: f32 = 0.18;
const SHEET_INTRO_TIME: f32 = 0.26;
const SHEET_START_OFFSET_Y: f32 = 18.0;
const SHEET_START_SCALE: f32 = 0.97;
const PALETTE_START_SCALE: f32 = 0.97;
const PALETTE_START_OFFSET_Y: f32 = 8.0;
const POPOVER_INTRO_TIME: f32 = 0.20;
const POPOVER_START_SCALE: f32 = 0.96;
const CLOSE_SPRING_RESPONSE: f32 = 0.18;
const CLOSE_SCALE: f32 = 0.965;
const CLOSE_OFFSET_Y: f32 = -6.0;
const CLOSE_OFFSET_Y_SHEET: f32 = 14.0;
/// The card spring of a palette (C# `UISpringPreset.Snappy`).
const PALETTE_RESPONSE: f32 = 0.28;
const PALETTE_DAMPING: f32 = 0.96;

/// What the card is doing as it comes or goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogMotion {
    None,
    /// A plain card fading in.
    Fade,
    SheetIntro,
    PopoverIntro,
    PaletteIntro,
    Closing,
}

const DOUBLE_CLICK_SECS: f64 = 0.45;

/// The ground of a dialog: the art a skin has for one, or that of all that opens over the rest.
fn paint_ground(ctx: &mut Paint<'_>, card: Rect) {
    let t = ctx.theme;
    let round = t.popup_radius(corner::FLOAT);
    parts::shadow(ctx.canvas, t, card, round, Elevation::E4);
    if ctx.skin("dialog", SkinState::Normal, card, Color::WHITE) {
        return;
    }
    parts::lifted(ctx.canvas, t, card, round, t.popup(), Elevation::Flat);
    let more = Appearance::current().increase_contrast;
    let (thick, ink) = if more { (line::MARK, t.ink()) } else { (line::THIN, t.line()) };
    ctx.canvas.stroke_rect(card, round, thick, ink);
}

/// A button of a dialog, which draws and presses its own.
fn paint_button(ctx: &mut Paint<'_>, area: Rect, face: Face<'_>, variant: Variant, state: State, has_keyboard: bool) {
    parts::button(ctx.canvas, ctx.font, ctx.theme, area, face, variant, state);
    if ctx.focus_visible() && has_keyboard && state != State::Off {
        parts::ring(ctx.canvas, ctx.theme, area, ctx.theme.radius(corner::BUTTON));
    }
}

fn draw_checkerboard(canvas: &mut Canvas, area: Rect, cell: f32, alpha: f32) {
    if area.is_empty() || cell <= 0.0 {
        return;
    }
    let light = Color::rgba(0.82, 0.82, 0.84, alpha);
    let dark = Color::rgba(0.54, 0.54, 0.58, alpha);
    canvas.clipped(area, |c| {
        c.fill_rect(area, light);
        let mut row = 0usize;
        let mut y = area.y;
        while y < area.bottom() {
            let h = cell.min(area.bottom() - y);
            let mut x = area.x + if row % 2 == 1 { cell } else { 0.0 };
            while x < area.right() {
                let w = cell.min(area.right() - x);
                c.fill_rect(Rect::new(x, y, w, h), dark);
                x += cell * 2.0;
            }
            y += cell;
            row += 1;
        }
    });
}

fn draw_left_text(canvas: &mut Canvas, font: &Font, text: &str, rect: Rect, px: f32, color: Color) {
    if text.is_empty() || rect.is_empty() {
        return;
    }
    let size = font.measure(text, px);
    let pos = Vec2::new(rect.x, rect.y + (rect.height - size.y).max(0.0) * 0.5);
    canvas.clipped(rect, |c| {
        let _ = c.text(font, text, pos, px, color);
    });
}

/// `text` in lines that are no wider than `max_width`.
#[must_use]
pub fn wrap_lines(font: &Font, text: &str, px: f32, max_width: f32) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let limit = max_width.max(40.0);
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let para = para.strip_suffix('\r').unwrap_or(para);
        if para.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in para.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if font.measure(&candidate, px).x > limit {
                if !current.is_empty() {
                    lines.push(current);
                }
                let mut pieces = break_word(font, word, px, limit);
                current = pieces.pop().unwrap_or_default();
                lines.append(&mut pieces);
            } else {
                current = candidate;
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    lines
}

/// The lines of code or of a path, letter by letter, where a line that is too long goes on in the next.
pub(crate) fn wrap_code(font: &Font, code: &str, px: f32, max_width: f32) -> Vec<String> {
    let code = code.trim_end();
    if code.is_empty() {
        return Vec::new();
    }
    let limit = max_width.max(40.0);
    code.lines().flat_map(|line| break_word(font, line, px, limit)).collect()
}

/// Something without spaces in pieces that fit, cut behind a mark such as the one between two folders if there is one near
/// the end of a piece.
fn break_word(font: &Font, word: &str, px: f32, limit: f32) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut rest = word;
    while font.measure(rest, px).x > limit {
        // The most letters that fit, at least one.
        let ends: Vec<usize> = rest.char_indices().skip(1).map(|(at, _)| at).collect();
        let fit = ends.partition_point(|end| font.measure(&rest[..*end], px).x <= limit).max(1);
        let Some(mut end) = ends.get(fit - 1).copied() else { break };
        let mark = rest[..end].rfind(['/', '\\', '-', '_', '.', ' ', '&', '?', '=']).map(|at| at + 1);
        if let Some(mark) = mark.filter(|mark| *mark > end / 2) {
            end = mark;
        }
        pieces.push(rest[..end].to_owned());
        rest = &rest[end..];
    }
    pieces.push(rest.to_owned());
    pieces
}

/// How far a turn of the wheel goes, up is positive.
fn wheel_pixels(scroll: &Scroll) -> f32 {
    scroll.delta.y
        * match scroll.unit {
            ScrollUnit::Pixels => 1.0,
            ScrollUnit::Lines => 40.0,
            ScrollUnit::Pages => 200.0,
        }
}

/// The most room a dialog takes in `container`.
fn room_in(container: Rect) -> Vec2 {
    Vec2::new((container.width - 24.0).max(240.0), (container.height - 24.0).max(120.0))
}

/// How the parts of a card lie, from its upper left corner.
struct Laid {
    size: Vec2,
    heading: Vec<String>,
    lines: Vec<String>,
    code: Vec<String>,
    /// Where the list of facts begins, from the beginning of the text.
    facts: Option<f32>,
    /// Where the text begins, how high it is and how much of that is seen.
    text: f32,
    text_high: f32,
    seen: f32,
    /// Where the widgets of the body go.
    body: f32,
    /// Where the line over the buttons is.
    foot: f32,
    /// How wide each button is, in the order of the choices.
    buttons: Vec<f32>,
    /// More than one if the buttons stand below each other.
    rows: usize,
}

fn is_left_pointer_down(event: &Event) -> Option<Vec2> {
    match &event.event {
        InputEvent::Pointer(p)
            if p.phase == Phase::Down
                && (p.button == MouseButton::Left || p.kind != PointerKind::Mouse) =>
        {
            Some(p.position)
        }
        _ => None,
    }
}

fn is_pointer_up(event: &Event) -> Option<(MouseButton, Vec2)> {
    match &event.event {
        InputEvent::Pointer(p) if matches!(p.phase, Phase::Up | Phase::Cancel) => {
            Some((p.button, p.position))
        }
        _ => None,
    }
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

fn slice_chars(s: &str, start: usize, end: usize) -> &str {
    let (a, b) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let len = char_len(s);
    let sb = char_to_byte(s, a.min(len));
    let eb = char_to_byte(s, b.min(len));
    &s[sb..eb]
}

/// `text` with what the input method is `composing` put in at the `caret` (in characters).
fn compose<'a>(text: &'a str, composing: &str, caret: usize) -> std::borrow::Cow<'a, str> {
    if composing.is_empty() {
        return std::borrow::Cow::Borrowed(text);
    }
    let at = char_to_byte(text, caret.min(char_len(text)));
    let mut shown = String::with_capacity(text.len() + composing.len());
    shown.push_str(&text[..at]);
    shown.push_str(composing);
    shown.push_str(&text[at..]);
    std::borrow::Cow::Owned(shown)
}

/// Shared single-line text input state used by hex and path/name fields inside dialogs.
#[derive(Clone, Debug, Default)]
struct LineInput {
    text: String,
    placeholder: String,
    caret: usize,
    selection: Option<(usize, usize)>,
    scroll_x: f32,
    /// What the input method is composing at the caret, shown underlined until it commits.
    composing: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineKeyOutcome {
    None,
    /// The caret or selection moved: needs a redraw, nothing else.
    Moved,
    /// The composition changed: needs a redraw, nothing else.
    Composing,
    Edited,
    Submitted,
    Cancelled,
    Copied,
}

impl LineInput {
    fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let caret = char_len(&text);
        Self {
            text,
            placeholder: String::new(),
            caret,
            selection: None,
            scroll_x: 0.0,
            composing: String::new(),
        }
    }

    fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.caret = char_len(&self.text);
        self.selection = None;
        self.scroll_x = 0.0;
        self.composing.clear();
    }

    /// The text with what is being composed put in at the caret.
    fn shown(&self) -> std::borrow::Cow<'_, str> {
        compose(&self.text, &self.composing, self.caret)
    }

    /// Where the caret is when the input is drawn in `rect`, for the system's input method window.
    fn caret_rect(&self, rect: Rect, font: &Font, px: f32) -> Rect {
        let shown = self.shown();
        let upto = self.caret.min(char_len(&self.text)) + char_len(&self.composing);
        let x = rect.x + space::INNER - self.scroll_x + font.measure(slice_chars(&shown, 0, upto), px).x;
        Rect::new(x, rect.y + 4.0, line::CARET, (rect.height - 8.0).max(4.0))
    }

    fn select_all(&mut self) {
        let len = char_len(&self.text);
        self.selection = Some((0, len));
        self.caret = len;
    }

    fn select_range(&mut self, start: usize, end: usize) {
        let len = char_len(&self.text);
        let a = start.min(len);
        let b = end.min(len);
        self.selection = Some((a, b));
        self.caret = b;
    }

    fn selection_range(&self) -> Option<(usize, usize)> {
        self.selection
            .and_then(|(a, b)| (a != b).then_some((a.min(b), a.max(b))))
    }

    fn selected_text(&self) -> String {
        match self.selection_range() {
            Some((a, b)) => slice_chars(&self.text, a, b).to_string(),
            None => self.text.clone(),
        }
    }

    fn delete_selection(&mut self) -> bool {
        let Some((a, b)) = self.selection_range() else {
            return false;
        };
        let sb = char_to_byte(&self.text, a);
        let eb = char_to_byte(&self.text, b);
        self.text.replace_range(sb..eb, "");
        self.caret = a;
        self.selection = None;
        true
    }

    fn insert_filtered(&mut self, input: &str, filter: impl Fn(char) -> bool) -> bool {
        let filtered: String = input
            .chars()
            .filter(|&c| !c.is_control() && filter(c))
            .collect();
        if filtered.is_empty() {
            return false;
        }
        self.delete_selection();
        let b = char_to_byte(&self.text, self.caret.min(char_len(&self.text)));
        self.text.insert_str(b, &filtered);
        self.caret += char_len(&filtered);
        true
    }

    fn move_caret(&mut self, pos: usize, shift: bool) {
        let pos = pos.min(char_len(&self.text));
        if shift {
            let anchor = self.selection.map(|(a, _)| a).unwrap_or(self.caret);
            self.selection = Some((anchor, pos));
        } else {
            self.selection = None;
        }
        self.caret = pos;
    }

    fn handle_pointer_down(&mut self, rect: Rect, pos: Vec2, font: &Font, px: f32) {
        let local_x = (pos.x - (rect.x + 8.0) + self.scroll_x).max(0.0);
        let len = char_len(&self.text);
        let mut best = 0;
        let mut best_dist = f32::INFINITY;
        for i in 0..=len {
            let w = font.measure(slice_chars(&self.text, 0, i), px).x;
            let d = (w - local_x).abs();
            if d < best_dist {
                best_dist = d;
                best = i;
            }
        }
        self.caret = best;
        self.selection = None;
    }

    fn handle_event(
        &mut self,
        ctx: &mut EventCtx,
        event: &Event,
        filter: impl Fn(char) -> bool,
    ) -> LineKeyOutcome {
        match &event.event {
            InputEvent::Composition { text, .. } => {
                let composing: String = text.chars().filter(|c| !c.is_control()).collect();
                if composing == self.composing {
                    return LineKeyOutcome::None;
                }
                self.composing = composing;
                LineKeyOutcome::Composing
            }
            InputEvent::Text(text) => {
                self.composing.clear();
                if self.insert_filtered(text, filter) {
                    return LineKeyOutcome::Edited;
                }
                LineKeyOutcome::None
            }
            InputEvent::Paste(text) => {
                self.composing.clear();
                if self.insert_filtered(text, filter) {
                    return LineKeyOutcome::Edited;
                }
                LineKeyOutcome::None
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                let mods = event.modifiers;
                if mods.primary() {
                    match key {
                        Key::A => {
                            self.select_all();
                            return LineKeyOutcome::Moved;
                        }
                        Key::C => {
                            ctx.copy_text(self.selected_text());
                            return LineKeyOutcome::Copied;
                        }
                        _ => {}
                    }
                }
                match key {
                    Key::Enter | Key::KeypadEnter => LineKeyOutcome::Submitted,
                    Key::Escape => LineKeyOutcome::Cancelled,
                    Key::Backspace => {
                        if self.delete_selection() {
                            return LineKeyOutcome::Edited;
                        }
                        if self.caret > 0 {
                            let a = self.caret - 1;
                            let sb = char_to_byte(&self.text, a);
                            let eb = char_to_byte(&self.text, self.caret);
                            self.text.replace_range(sb..eb, "");
                            self.caret = a;
                            return LineKeyOutcome::Edited;
                        }
                        LineKeyOutcome::None
                    }
                    Key::Delete => {
                        if self.delete_selection() {
                            return LineKeyOutcome::Edited;
                        }
                        let len = char_len(&self.text);
                        if self.caret < len {
                            let sb = char_to_byte(&self.text, self.caret);
                            let eb = char_to_byte(&self.text, self.caret + 1);
                            self.text.replace_range(sb..eb, "");
                            return LineKeyOutcome::Edited;
                        }
                        LineKeyOutcome::None
                    }
                    Key::Left => {
                        self.move_caret(self.caret.saturating_sub(1), mods.shift);
                        LineKeyOutcome::Moved
                    }
                    Key::Right => {
                        self.move_caret(self.caret + 1, mods.shift);
                        LineKeyOutcome::Moved
                    }
                    Key::Home => {
                        self.move_caret(0, mods.shift);
                        LineKeyOutcome::Moved
                    }
                    Key::End => {
                        self.move_caret(char_len(&self.text), mods.shift);
                        LineKeyOutcome::Moved
                    }
                    _ => LineKeyOutcome::None,
                }
            }
            _ => LineKeyOutcome::None,
        }
    }

    fn paint(
        &mut self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        rect: Rect,
        px: f32,
        focused: bool,
        invalid: bool,
    ) {
        let pad_x = space::INNER;
        let inner_w = (rect.width - pad_x * 2.0).max(1.0);
        let shown = compose(&self.text, &self.composing, self.caret);
        let caret_at = self.caret.min(char_len(&self.text));
        let composing_len = char_len(&self.composing);
        let caret_x = font
            .measure(slice_chars(&shown, 0, caret_at + composing_len), px)
            .x;
        if caret_x - self.scroll_x > inner_w - 2.0 {
            self.scroll_x = caret_x - inner_w + 2.0;
        }
        if caret_x - self.scroll_x < 0.0 {
            self.scroll_x = caret_x;
        }
        self.scroll_x = self.scroll_x.max(0.0);

        parts::field(canvas, theme, rect, true, if focused { State::Pressed } else { State::Rest });
        if invalid {
            canvas.stroke_rect(rect, theme.radius(corner::FIELD), line::THIN, theme.wrong());
        }

        let inner = Rect::new(
            rect.x + pad_x,
            rect.y + 2.0,
            inner_w,
            (rect.height - 4.0).max(1.0),
        );
        let line_h = font.line_height(px);
        let text_y = rect.y + (rect.height - line_h).max(0.0) * 0.5;
        let base_x = inner.x - self.scroll_x;

        canvas.clipped(inner, |c| {
            if focused && composing_len == 0 {
                if let Some((a, b)) = self.selection_range() {
                    let x0 = base_x + font.measure(slice_chars(&self.text, 0, a), px).x;
                    let x1 = base_x + font.measure(slice_chars(&self.text, 0, b), px).x;
                    c.fill_rect(
                        Rect::new(
                            x0,
                            rect.y + 4.0,
                            (x1 - x0).max(2.0),
                            (rect.height - 8.0).max(4.0),
                        ),
                        theme.selection,
                    );
                }
            }
            if shown.is_empty() && !self.placeholder.is_empty() {
                let _ = c.text(
                    font,
                    &self.placeholder,
                    Vec2::new(inner.x, text_y),
                    px,
                    theme.quiet(),
                );
            } else if !shown.is_empty() {
                let _ = c.text(font, &shown, Vec2::new(base_x, text_y), px, theme.ink());
            }
            if composing_len > 0 {
                let from = base_x + font.measure(slice_chars(&shown, 0, caret_at), px).x;
                c.fill_rect(
                    Rect::new(
                        from,
                        text_y + line_h - 1.0,
                        (base_x + caret_x - from).max(1.0),
                        1.0,
                    ),
                    theme.ink(),
                );
            }
            if focused {
                let cx = base_x + caret_x;
                c.fill_rect(
                    Rect::new(cx, text_y, line::CARET, line_h),
                    theme.accent,
                );
            }
        });
    }
}

/// Modal backdrop scrim that dims content underneath and blocks pointer/scroll bleed-through.
///
/// Mirrors C# `UIScrim`.
#[derive(Clone, Debug)]
pub struct Scrim {
    pub color: Color,
    pub dismiss_on_press: bool,
    pub absorb_scroll: bool,
    pub visible: bool,
}

impl Default for Scrim {
    fn default() -> Self {
        Self::new()
    }
}

impl Scrim {
    pub fn new() -> Self {
        Self {
            color: Color::rgba(0.0, 0.0, 0.0, SCRIM_ALPHA),
            dismiss_on_press: false,
            absorb_scroll: true,
            visible: true,
        }
    }

    pub fn sheet() -> Self {
        Self {
            color: Color::rgba(0.0, 0.0, 0.0, SCRIM_ALPHA * 0.75),
            ..Self::new()
        }
    }

    pub fn dismissible() -> Self {
        Self {
            dismiss_on_press: true,
            ..Self::new()
        }
    }
}

impl Widget for Scrim {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        if self.visible {
            available.max(Vec2::ZERO)
        } else {
            Vec2::ZERO
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.visible && self.color.a > 0.0 {
            ctx.canvas.fill_rect(ctx.bounds, self.color);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.visible || !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(p) => {
                if p.phase == Phase::Down && self.dismiss_on_press {
                    ctx.emit(Action::Custom("scrim.dismiss".to_string()));
                    ctx.emit(Action::Pressed);
                }
                ctx.consume();
            }
            InputEvent::Scroll(_) if self.absorb_scroll => {
                ctx.consume();
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.visible
    }
}

/// Validation hook for a [`DialogChoice`]. Returning `false` rejects activation (no close, no outcome).
#[derive(Clone)]
pub struct DialogValidator(Arc<dyn Fn() -> bool + Send + Sync>);

impl DialogValidator {
    pub fn new(f: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    fn allows(&self) -> bool {
        (self.0)()
    }
}

impl std::fmt::Debug for DialogValidator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DialogValidator(..)")
    }
}

/// One answer to a [`Dialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogChoice {
    pub label: String,
    /// It runs foreign code or can't be undone. The first answer being so makes the last one the usual one, and none of
    /// the buttons stands out.
    pub risky: bool,
    /// It answers nothing but shows more about the question, so it stands apart from the others.
    pub aside: bool,
    pub enabled: bool,
}

impl DialogChoice {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            risky: false,
            aside: false,
            enabled: true,
        }
    }

    pub fn risky(mut self, risky: bool) -> Self {
        self.risky = risky;
        self
    }

    #[must_use]
    pub fn aside(mut self) -> Self {
        self.aside = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Presentation style for [`Dialog`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogMode {
    #[default]
    Modal,
    Sheet,
    Popup,
}

/// Result produced when a [`Dialog`] is closed by a choice or Escape/outside press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogOutcome {
    Choice { index: usize, label: String },
    Cancelled,
}

/// A question with its answers, or something to know with one button.
///
/// - The answer that Enter gives stands at the right and has the key on it. It is the first one, in the accent. If the
///   first one is [`risky`](DialogChoice::risky) it is the last one, and no button stands out.
/// - Escape gives the last answer, which is the one that changes nothing. Of three answers and more it stands alone at the
///   left, as does what is [`aside`](DialogChoice::aside). If every answer changes something, Escape gives none, see
///   [`that_can_be_left`](Self::that_can_be_left).
/// - Left, Right and Tab go through the buttons, Enter and Space press the one that has the keyboard.
/// - A command, a path or an address goes into [`with_code`](Self::with_code), which shows all of it.
/// - More text than there is room for scrolls, and buttons that don't fit beside each other stand below each other.
/// - A popup is put beside something with [`place_at`](Self::place_at) and goes with a press outside of it.
#[derive(Clone, Debug)]
pub struct Dialog {
    heading: String,
    message: String,
    /// What is shown letter by letter on a ground of its own: a command, a path, an address.
    code: String,
    facts: Vec<(String, String)>,
    /// How far the text is scrolled, which only one has that doesn't fit.
    scrolled: f32,
    /// Escape closes it without an answer.
    can_be_left: bool,
    choices: Vec<DialogChoice>,
    choice_validators: Vec<Option<DialogValidator>>,
    mode: DialogMode,
    dims: bool,
    dismiss_on_outside_press: bool,
    cancelled_outside: bool,
    open: bool,
    outcome: Option<DialogOutcome>,
    focused_button: usize,
    hovered_button: Option<usize>,
    pressed_button: Option<usize>,
    placed_at: Option<(Vec2, f32)>,
    top_bar_height: f32,
    card_width: f32,
    shake_elapsed: Option<f32>,
    body_size: Vec2,
    body_tab_stops: bool,
    had_focus: bool,
    keep_button_focus: bool,
    tab_direction: Option<bool>,
    closed_pending: bool,
    motion: DialogMotion,
    intro_pending: bool,
    /// How far the plain fade-in is, 0 to 1, and the shade's.
    fade_t: f32,
    scrim_t: f32,
    spring_y: UISpring,
    spring_scale: UISpring,
    spring_opacity: UISpring,
    closing: bool,
    /// The factor of the text size the caller asked for, zero for the theme's alone.
    text_scale: f32,
    /// What the theme says, derived: the size of the heading and of the text and the labels at scale 1.
    heading_base: f32,
    body_base: f32,
}

impl Dialog {
    pub fn new(
        heading: impl Into<String>,
        message: impl Into<String>,
        mut choices: Vec<DialogChoice>,
    ) -> Self {
        if choices.is_empty() {
            choices.push(DialogChoice::new("OK"));
        }
        let focused_button = default_dialog_focus(&choices);
        let choice_validators = vec![None; choices.len()];
        Self {
            heading: heading.into(),
            message: message.into(),
            code: String::new(),
            facts: Vec::new(),
            scrolled: 0.0,
            can_be_left: false,
            choices,
            choice_validators,
            mode: DialogMode::Modal,
            dims: true,
            dismiss_on_outside_press: false,
            cancelled_outside: false,
            open: true,
            outcome: None,
            focused_button,
            hovered_button: None,
            pressed_button: None,
            placed_at: None,
            top_bar_height: 0.0,
            card_width: DIALOG_DEFAULT_WIDTH,
            shake_elapsed: None,
            body_size: Vec2::ZERO,
            body_tab_stops: false,
            had_focus: false,
            keep_button_focus: false,
            tab_direction: None,
            closed_pending: false,
            motion: DialogMotion::None,
            intro_pending: true,
            fade_t: 1.0,
            scrim_t: 1.0,
            spring_y: UISpring::new(0.0),
            spring_scale: UISpring::new(1.0),
            spring_opacity: UISpring::new(1.0),
            closing: false,
            text_scale: 0.0,
            heading_base: text::HEAD,
            body_base: text::NAME,
        }
    }

    /// Make the text bigger or smaller by a factor of the size the theme says (1.0). Zero, or anything that is not a
    /// positive number, is the theme's alone. What is set is kept as it is when the theme changes.
    /// Attaches a validation hook to a choice. Returning `false` rejects activation (button/Enter/Escape/cancel)
    /// without closing or emitting an outcome, matching C# `DialogChoice.Validate`.
    pub fn set_choice_validator(
        &mut self,
        index: usize,
        validate: impl Fn() -> bool + Send + Sync + 'static,
    ) {
        if let Some(slot) = self.choice_validators.get_mut(index) {
            *slot = Some(DialogValidator::new(validate));
        }
    }

    pub fn with_choice_validator(
        mut self,
        index: usize,
        validate: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        self.set_choice_validator(index, validate);
        self
    }

    pub fn clear_choice_validator(&mut self, index: usize) {
        if let Some(slot) = self.choice_validators.get_mut(index) {
            *slot = None;
        }
    }

    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }

    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    fn scaled(&self, px: f32) -> f32 {
        if self.text_scale > 0.0 {
            px * self.text_scale
        } else {
            px
        }
    }

    /// The size of the heading, the same in the card's size, its paint and its hit rects.
    fn heading_px(&self) -> f32 {
        self.scaled(self.heading_base)
    }

    /// The size of the message and of the labels of the buttons.
    fn text_px(&self) -> f32 {
        self.scaled(self.body_base)
    }

    pub fn info(heading: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(heading, message, vec![DialogChoice::new("OK")])
    }

    pub fn confirm(
        heading: impl Into<String>,
        message: impl Into<String>,
        confirm: impl Into<String>,
        cancel: impl Into<String>,
    ) -> Self {
        Self::new(
            heading,
            message,
            vec![DialogChoice::new(confirm), DialogChoice::new(cancel)],
        )
    }

    pub fn danger_confirm(
        heading: impl Into<String>,
        message: impl Into<String>,
        confirm: impl Into<String>,
        cancel: impl Into<String>,
    ) -> Self {
        Self::new(
            heading,
            message,
            vec![
                DialogChoice::new(confirm).risky(true),
                DialogChoice::new(cancel),
            ],
        )
    }

    pub fn sheet(
        heading: impl Into<String>,
        message: impl Into<String>,
        choices: Vec<DialogChoice>,
    ) -> Self {
        Self::new(heading, message, choices).with_mode(DialogMode::Sheet)
    }

    pub fn popup(
        heading: impl Into<String>,
        message: impl Into<String>,
        choices: Vec<DialogChoice>,
    ) -> Self {
        Self::new(heading, message, choices).with_mode(DialogMode::Popup)
    }

    pub fn with_mode(mut self, mode: DialogMode) -> Self {
        self.mode = mode;
        self.intro_pending = true;
        match mode {
            DialogMode::Modal => {
                self.dims = true;
                self.dismiss_on_outside_press = false;
            }
            DialogMode::Sheet => {
                self.dims = true;
                self.dismiss_on_outside_press = false;
            }
            DialogMode::Popup => {
                self.dims = false;
                self.dismiss_on_outside_press = true;
            }
        }
        self
    }

    pub fn with_dims(mut self, dims: bool) -> Self {
        self.dims = dims;
        self
    }

    pub fn with_dismiss_on_outside_press(mut self, dismiss: bool) -> Self {
        self.dismiss_on_outside_press = dismiss;
        self
    }

    pub fn with_top_bar_height(mut self, height: f32) -> Self {
        self.top_bar_height = height.max(0.0);
        self
    }

    pub fn with_card_width(mut self, width: f32) -> Self {
        self.card_width = width.max(240.0);
        self
    }

    /// Shows `code` below the message, letter by letter on a ground of its own: the command that would run, the address that
    /// would open. Its lines stay as they are, and a long one goes on in the next.
    #[must_use]
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = code.into();
        self
    }

    /// Lists names with what belongs to them below the text, such as the settings that would change and what they become. Names are
    /// on the left and the rest is on the right, and a long list scrolls while the buttons stay in sight.
    #[must_use]
    pub fn with_facts(mut self, facts: impl IntoIterator<Item = (String, String)>) -> Self {
        self.facts = facts.into_iter().collect();
        self
    }

    /// Lets Escape close the question without an answer, for one whose answers all change something. The last answer isn't
    /// the one that changes nothing then.
    #[must_use]
    pub fn that_can_be_left(mut self) -> Self {
        self.can_be_left = true;
        self
    }

    /// Room for what goes between the text and the buttons, for a dialog of settings made out of a question (the
    /// C# `UIDialog.Body`): the card grows to hold a slot of this size, [`body_rect`](Self::body_rect) says
    /// where it is, and the widgets of the body are put there. Zero for no body.
    pub fn with_body_size(mut self, size: Vec2) -> Self {
        self.set_body_size(size);
        self
    }

    /// Change the size of the body slot, see [`with_body_size`](Self::with_body_size). What can't be a size
    /// (negative, not finite) is none.
    pub fn set_body_size(&mut self, size: Vec2) {
        let clean = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        self.body_size = Vec2::new(clean(size.x), clean(size.y));
    }

    pub fn body_size(&self) -> Vec2 {
        self.body_size
    }

    /// Where the body slot is for a dialog shown in `container`: under the heading and the text, left aligned in
    /// the card as C#'s is, no wider than the card's inside. Empty when there is no body.
    pub fn body_rect(&self, font: &Font, container: Rect) -> Rect {
        if self.body_size.y <= 0.0 {
            return Rect::ZERO;
        }
        let card = self.card_rect(font, container);
        let laid = self.lay(font, room_in(container));
        let inner_w = (card.width - DIALOG_PAD * 2.0).max(40.0);
        let width = if self.body_size.x > 0.0 {
            self.body_size.x.min(inner_w)
        } else {
            inner_w
        };
        Rect::new(card.x + DIALOG_PAD, card.y + laid.body, width, self.body_size.y)
    }

    pub fn place_at(&mut self, point: Vec2, line_height: f32) {
        self.placed_at = Some((point, line_height.max(0.0)));
        if self.open && self.mode == DialogMode::Popup {
            self.start_intro();
        }
    }

    pub fn heading(&self) -> &str {
        &self.heading
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = message.into();
    }

    /// What [`with_facts`](Self::with_facts) was given.
    pub fn facts(&self) -> &[(String, String)] {
        &self.facts
    }

    /// What [`with_code`](Self::with_code) was given.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// How far the text is scrolled, zero for one that fits.
    pub fn scrolled(&self) -> f32 {
        self.scrolled
    }

    pub fn choices(&self) -> &[DialogChoice] {
        &self.choices
    }

    pub fn mode(&self) -> DialogMode {
        self.mode
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn outcome(&self) -> Option<&DialogOutcome> {
        self.outcome.as_ref()
    }

    pub fn cancelled_outside(&self) -> bool {
        self.cancelled_outside
    }

    pub fn focused_button(&self) -> usize {
        self.focused_button
    }

    pub fn primary_button(&self) -> Option<usize> {
        (self.choices.len() > 1 && !self.choices[0].risky).then_some(0)
    }

    pub fn reopen(&mut self) {
        self.intro_pending = true;
        self.closing = false;
        self.closed_pending = false;
        self.motion = DialogMotion::None;
        self.open = true;
        self.outcome = None;
        self.cancelled_outside = false;
        self.pressed_button = None;
        self.hovered_button = None;
        self.focused_button = default_dialog_focus(&self.choices);
        self.scrolled = 0.0;
    }

    /// Take the dialog down without picking anything (the C# `Close`): it goes the way a picked one does.
    pub fn close(&mut self) {
        self.finish();
    }

    /// Whether the dialog is on its way out, still painted and taking nothing, see the `dialog.closed` action.
    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// Whether the card is moving in or out right now.
    pub fn is_animating(&self) -> bool {
        self.motion != DialogMotion::None
    }

    /// Say whether the widgets of the body (see [`body_rect`](Self::body_rect)) take Tab. With none, Tab goes
    /// round the buttons and no further, which is all that is in the dialog; with some, it leaves the buttons at
    /// either end for the next widget of the dialog, which is the first or the last of the body, and comes back
    /// from there: the UI's own walk, held inside the dialog by it being modal ([`Ui::set_modal`](crate::Ui::set_modal)).
    pub fn set_body_tab_stops(&mut self, stops: bool) {
        self.body_tab_stops = stops;
    }

    /// The dialog's own way out of the open state: what a picked choice, escape, a press outside and `close` all
    /// come to. The card goes on its spring, or at once with motion reduced.
    fn finish(&mut self) {
        let was_open = self.open;
        self.open = false;
        self.pressed_button = None;
        self.hovered_button = None;
        self.shake_elapsed = None;
        if !was_open {
            return;
        }
        if Appearance::motion_speed() <= 0.0 || self.intro_pending {
            // Nothing to play: it is gone, and says so on the next tick
            self.motion = DialogMotion::None;
            self.closing = false;
            self.closed_pending = true;
            return;
        }
        // From wherever the card is, the springs keep their velocity into the way out
        let (scale, y, opacity) = self.card_visuals();
        if self.motion == DialogMotion::None || self.motion == DialogMotion::Fade {
            self.spring_scale.snap(scale);
            self.spring_y.snap(y);
            self.spring_opacity.snap(opacity);
        }
        self.spring_scale.set_target(CLOSE_SCALE);
        self.spring_y.set_target(if self.mode == DialogMode::Sheet {
            CLOSE_OFFSET_Y_SHEET
        } else {
            CLOSE_OFFSET_Y
        });
        self.spring_opacity.set_target(0.0);
        self.motion = DialogMotion::Closing;
        self.closing = true;
    }

    /// Scale, lowering in layout units and opacity of the card now (the shade has its own, see `scrim_alpha`).
    fn card_visuals(&self) -> (f32, f32, f32) {
        match self.motion {
            DialogMotion::None => (1.0, 0.0, 1.0),
            DialogMotion::Fade => (1.0, 0.0, self.fade_t.clamp(0.0, 1.0)),
            _ => (
                self.spring_scale.value(),
                self.spring_y.value(),
                self.spring_opacity.value().clamp(0.0, 1.0),
            ),
        }
    }

    fn scrim_alpha(&self) -> f32 {
        match self.motion {
            DialogMotion::Closing => self.spring_opacity.value().clamp(0.0, 1.0),
            DialogMotion::Fade | DialogMotion::SheetIntro => self.scrim_t.clamp(0.0, 1.0),
            _ => 1.0,
        }
    }

    /// Start the way in that the mode has, once the dialog is first looked after (C# `PlayIntro` and the
    /// `Start*Intro`s); still where it is with motion reduced.
    fn start_intro(&mut self) {
        self.intro_pending = false;
        self.closing = false;
        if Appearance::motion_speed() <= 0.0 {
            self.motion = DialogMotion::None;
            return;
        }
        match self.mode {
            DialogMode::Modal => {
                self.motion = DialogMotion::Fade;
                self.fade_t = 0.0;
                self.scrim_t = 0.0;
            }
            DialogMode::Sheet => {
                self.motion = DialogMotion::SheetIntro;
                self.scrim_t = 0.0;
                self.spring_y.snap(SHEET_START_OFFSET_Y);
                self.spring_y.set_target(0.0);
                self.spring_scale.snap(SHEET_START_SCALE);
                self.spring_scale.set_target(1.0);
                self.spring_opacity.snap(0.0);
                self.spring_opacity.set_target(1.0);
            }
            DialogMode::Popup if self.placed_at.is_some() => {
                self.motion = DialogMotion::PopoverIntro;
                self.spring_y.snap(0.0);
                self.spring_opacity.snap(1.0);
                self.spring_scale.snap(POPOVER_START_SCALE);
                self.spring_scale.set_target(1.0);
            }
            DialogMode::Popup => {
                self.motion = DialogMotion::PaletteIntro;
                self.spring_scale.snap(PALETTE_START_SCALE);
                self.spring_scale.set_target(1.0);
                self.spring_y.snap(PALETTE_START_OFFSET_Y);
                self.spring_y.set_target(0.0);
                self.spring_opacity.snap(0.0);
                self.spring_opacity.set_target(1.0);
            }
        }
    }

    /// Move the card along its way, true while it is still moving.
    fn step_motion(&mut self, dt: f32) -> bool {
        let speed = Appearance::motion_speed();
        if self.motion != DialogMotion::None && speed <= 0.0 {
            // No motion: where it was going at once; a dialog on its way out is gone
            self.motion = DialogMotion::None;
            self.fade_t = 1.0;
            self.scrim_t = 1.0;
            self.spring_y.snap(0.0);
            self.spring_scale.snap(1.0);
            self.spring_opacity.snap(1.0);
            if self.closing {
                self.closed_pending = true;
            }
            self.closing = false;
            return true;
        }
        let dt = dt.max(0.0);
        let moving = match self.motion {
            DialogMotion::None => return false,
            DialogMotion::Fade => {
                self.fade_t = (self.fade_t + dt * speed / CARD_FADE_TIME).min(1.0);
                self.scrim_t = (self.scrim_t + dt * speed / SCRIM_FADE_TIME).min(1.0);
                self.fade_t < 1.0
            }
            DialogMotion::SheetIntro => {
                self.scrim_t = (self.scrim_t + dt * speed / SCRIM_FADE_TIME).min(1.0);
                let a = self
                    .spring_y
                    .step_with(dt, SHEET_INTRO_TIME, 1.0, speed, 0.1);
                let b = self.spring_scale.step_with(
                    dt,
                    SHEET_INTRO_TIME,
                    1.0,
                    speed,
                    UISpring::POSITION_EPSILON,
                );
                let c =
                    self.spring_opacity
                        .step_with(dt, SHEET_INTRO_TIME * 0.75, 1.0, speed, 0.004);
                a || b || c
            }
            DialogMotion::PopoverIntro => self.spring_scale.step_with(
                dt,
                POPOVER_INTRO_TIME,
                1.0,
                speed,
                UISpring::POSITION_EPSILON,
            ),
            DialogMotion::PaletteIntro => {
                let a = self.spring_scale.step_with(
                    dt,
                    PALETTE_RESPONSE,
                    PALETTE_DAMPING,
                    speed,
                    UISpring::POSITION_EPSILON,
                );
                let b = self
                    .spring_y
                    .step_with(dt, PALETTE_RESPONSE, PALETTE_DAMPING, speed, 0.1);
                let c = self.spring_opacity.step_with(
                    dt,
                    PALETTE_RESPONSE,
                    PALETTE_DAMPING,
                    speed,
                    0.004,
                );
                a || b || c
            }
            DialogMotion::Closing => {
                let a = self
                    .spring_scale
                    .step_with(dt, CLOSE_SPRING_RESPONSE, 1.0, speed, 0.002);
                let b = self
                    .spring_y
                    .step_with(dt, CLOSE_SPRING_RESPONSE, 1.0, speed, 0.1);
                let c = self
                    .spring_opacity
                    .step_with(dt, CLOSE_SPRING_RESPONSE, 1.0, speed, 0.005);
                a || b || c
            }
        };
        if !moving {
            if self.motion == DialogMotion::Closing {
                self.closing = false;
                self.closed_pending = true;
            }
            self.motion = DialogMotion::None;
        }
        true
    }

    /// Shakes the card, to say that what was asked of it can't be done. Still while the system asks for
    /// reduced motion.
    pub fn shake(&mut self) {
        if Appearance::motion_speed() > 0.0 {
            self.shake_elapsed = Some(0.0);
        }
    }

    pub fn shake_offset_x(&self) -> f32 {
        match self.shake_elapsed {
            Some(t) if t < SHAKE_DURATION => {
                9.0 * (-7.0 * t).exp() * (t * std::f32::consts::TAU * 3.5).sin()
            }
            _ => 0.0,
        }
    }

    pub fn pick(&mut self, index: usize) -> Option<DialogOutcome> {
        if !self.open || self.closing {
            return None;
        }
        let choice = self.choices.get(index)?;
        if !choice.enabled {
            return None;
        }
        if let Some(Some(validate)) = self.choice_validators.get(index) {
            if !validate.allows() {
                self.shake();
                return None;
            }
        }
        let outcome = DialogOutcome::Choice {
            index,
            label: choice.label.clone(),
        };
        self.outcome = Some(outcome.clone());
        self.finish();
        Some(outcome)
    }

    pub fn cancel(&mut self) -> Option<DialogOutcome> {
        if !self.open {
            return None;
        }
        let last = self.choices.len().saturating_sub(1);
        if !self.can_be_left && self.choices.get(last).is_some_and(|c| c.enabled) {
            return self.pick(last);
        }
        self.finish();
        self.outcome = Some(DialogOutcome::Cancelled);
        self.outcome.clone()
    }

    /// The buttons from the right to the left: the usual answer, the others in their order, and at the end what stands apart.
    fn order(&self) -> Vec<usize> {
        let usual = default_dialog_focus(&self.choices);
        let others = |aside: bool| (0..self.choices.len()).filter(move |at| *at != usual && self.is_aside(*at) == aside);
        std::iter::once(usual).chain(others(false)).chain(others(true)).collect()
    }

    /// Whether a button stands at the left edge, away from the answers.
    fn is_aside(&self, at: usize) -> bool {
        let last = self.choices.len().saturating_sub(1);
        let gives_up = at == last && last > 1 && !self.can_be_left;
        self.choices[at].aside || (gives_up && default_dialog_focus(&self.choices) != last)
    }

    fn variant_of(&self, at: usize) -> Variant {
        if self.primary_button() == Some(at) { Variant::Primary } else { Variant::Secondary }
    }

    /// What a button has on it. The usual answer has the key that gives it.
    fn face_of(&self, at: usize) -> Face<'_> {
        let face = Face::text(&self.choices[at].label).at(self.text_px());
        if at == default_dialog_focus(&self.choices) { face.with_keys(ENTER) } else { face }
    }

    fn code_font(&self) -> Font {
        Font::mono()
    }

    fn code_px(&self) -> f32 {
        self.scaled(text::SIDE)
    }

    fn fact_high(&self) -> f32 {
        self.scaled(FACT_ROW)
    }

    /// Lays the card out for a place that is `room` large.
    fn lay(&self, font: &Font, room: Vec2) -> Laid {
        let most = room.x.max(220.0);
        let buttons: Vec<f32> = (0..self.choices.len())
            .map(|at| parts::button_width(font, self.face_of(at), self.variant_of(at)).max(BUTTON_W))
            .collect();
        let row = buttons.iter().sum::<f32>() + buttons.len().saturating_sub(1) as f32 * BUTTON_GAP;
        // A body or buttons wider than the card make it wider, so the text wraps to the width it has in the end.
        let width = self.card_width.max(self.body_size.x.max(row) + DIALOG_PAD * 2.0).min(most);
        let inner = (width - DIALOG_PAD * 2.0).max(40.0);
        let rows = if row > inner { buttons.len() } else { 1 };
        let foot = height::FOOT + (rows - 1) as f32 * (height::BUTTON + BUTTON_GAP);

        let heading = wrap_lines(&font.semibold(), &self.heading, self.heading_px(), inner);
        let lines = wrap_lines(font, &self.message, self.text_px(), inner);
        let code = wrap_code(&self.code_font(), &self.code, self.code_px(), inner - CODE_PAD * 2.0);
        let words = lines.len() as f32 * font.line_height(self.text_px());
        let block = if code.is_empty() {
            0.0
        } else {
            code.len() as f32 * self.code_font().line_height(self.code_px()) + CODE_PAD * 2.0
        };
        let between = if words > 0.0 && block > 0.0 { DIALOG_GAP } else { 0.0 };
        let above = words + between + block;
        let facts = (!self.facts.is_empty()).then_some(if above > 0.0 { above + DIALOG_GAP } else { 0.0 });
        let text_high = facts.map_or(above, |from| from + self.facts.len() as f32 * self.fact_high());

        let mut y = DIALOG_PAD + heading.len() as f32 * font.line_height(self.heading_px());
        if !heading.is_empty() && text_high > 0.0 {
            y += space::INNER;
        }
        let text = y;
        let below = DIALOG_PAD + foot + if self.body_size.y > 0.0 { self.body_size.y + DIALOG_GAP } else { 0.0 };
        // At least two lines, or nobody would see that it scrolls.
        let seen = text_high.min((room.y - y - below).max(font.line_height(self.text_px()) * 2.0));
        y += seen;
        let body = if self.body_size.y > 0.0 {
            y += DIALOG_GAP;
            let body = y;
            y += self.body_size.y;
            body
        } else {
            y
        };
        y += DIALOG_PAD;
        Laid { size: Vec2::new(width, y + foot), heading, lines, code, facts, text, text_high, seen, body, foot: y, buttons, rows }
    }

    /// The most that the text can be scrolled in `container`.
    fn scroll_room(&self, font: &Font, container: Rect) -> f32 {
        let laid = self.lay(font, room_in(container));
        (laid.text_high - laid.seen).max(0.0)
    }

    /// Scrolls the text, whether there was anything to scroll.
    fn scroll_by(&mut self, font: &Font, container: Rect, by: f32) -> bool {
        let to = (self.scrolled + by).clamp(0.0, self.scroll_room(font, container));
        let moved = to != self.scrolled;
        self.scrolled = to;
        moved
    }

    pub fn card_rect(&self, font: &Font, container: Rect) -> Rect {
        let size = self.lay(font, room_in(container)).size;
        let shake_x = self.shake_offset_x();
        let mut rect = match self.mode {
            DialogMode::Modal => Rect::new(
                container.x + (container.width - size.x) * 0.5,
                container.y + (container.height - size.y) * 0.5,
                size.x,
                size.y,
            ),
            DialogMode::Sheet => Rect::new(
                container.x + (container.width - size.x) * 0.5,
                container.y + self.top_bar_height,
                size.x,
                size.y,
            ),
            DialogMode::Popup => {
                if let Some((at, line_h)) = self.placed_at {
                    let max_x = (container.right() - size.x).max(container.x);
                    let x = at.x.clamp(container.x, max_x);
                    let below_y = at.y + line_h;
                    let y = if below_y + size.y <= container.bottom() {
                        below_y
                    } else if at.y - size.y >= container.y {
                        at.y - size.y
                    } else {
                        below_y.clamp(container.y, (container.bottom() - size.y).max(container.y))
                    };
                    Rect::new(x, y, size.x, size.y)
                } else {
                    Rect::new(
                        container.x + (container.width - size.x) * 0.5,
                        container.y + 88.0,
                        size.x,
                        size.y,
                    )
                }
            }
        };
        rect.x += shake_x;
        rect
    }

    /// Where the button of each choice is, in the order of the choices.
    pub fn button_rects(&self, font: &Font, container: Rect) -> Vec<Rect> {
        let card = self.card_rect(font, container);
        let laid = self.lay(font, room_in(container));
        let mut rects = vec![Rect::ZERO; self.choices.len()];
        let (left, mut right) = (card.x + DIALOG_PAD, card.right() - DIALOG_PAD);
        let mut y = card.y + laid.foot + (height::FOOT - height::BUTTON) * 0.5;
        if laid.rows > 1 {
            for at in self.order() {
                rects[at] = Rect::new(left, y, right - left, height::BUTTON);
                y += height::BUTTON + BUTTON_GAP;
            }
            return rects;
        }
        let mut order = self.order();
        let mut x = left;
        while let Some(at) = order.pop_if(|at| self.is_aside(*at)) {
            rects[at] = Rect::new(x, y, laid.buttons[at], height::BUTTON);
            x += laid.buttons[at] + BUTTON_GAP;
        }
        for at in order {
            rects[at] = Rect::new(right - laid.buttons[at], y, laid.buttons[at], height::BUTTON);
            right -= laid.buttons[at] + BUTTON_GAP;
        }
        rects
    }

    /// The button Tab goes to from the focused one without going round: forward is to the right. `None` at the end, or
    /// with nothing to go to.
    fn ring_step(&self, forward: bool) -> Option<usize> {
        let order = self.order();
        let here = order.iter().position(|at| *at == self.focused_button)?;
        let is_on = |at: &&usize| self.choices[**at].enabled;
        if forward {
            order[..here].iter().rev().find(is_on).copied()
        } else {
            order[here + 1..].iter().find(is_on).copied()
        }
    }

    /// The button the buttons are come into by Tab in one direction: the one a walk that way starts at, the leftmost going
    /// forward and the rightmost going back.
    fn ring_start(&self, forward: bool) -> Option<usize> {
        let order = self.order();
        let is_on = |at: &&usize| self.choices[**at].enabled;
        if forward { order.iter().rev().find(is_on).copied() } else { order.iter().find(is_on).copied() }
    }

    fn cycle_focus(&mut self, forward: bool) {
        if let Some(next) = self.ring_step(forward).or_else(|| self.ring_start(forward)) {
            self.focused_button = next;
        }
    }

    fn emit_picked(&self, ctx: &mut EventCtx, outcome: DialogOutcome, cancelled: bool) {
        match outcome {
            DialogOutcome::Choice { index, label } => {
                ctx.emit(Action::Pressed);
                ctx.emit(Action::Selected(index));
                ctx.emit(Action::Submitted(label.clone()));
                if cancelled {
                    ctx.emit(Action::Custom("dialog.cancel".to_string()));
                } else {
                    ctx.emit(Action::Custom(format!("dialog.choice:{index}:{label}")));
                }
            }
            DialogOutcome::Cancelled => {
                ctx.emit(Action::Custom("dialog.cancel".to_string()));
            }
        }
    }

    fn paint_in_container(&self, ctx: &mut Paint<'_>, container: Rect) {
        if self.dims {
            let alpha = if self.mode == DialogMode::Sheet {
                SCRIM_ALPHA * 0.75
            } else {
                SCRIM_ALPHA
            } * self.scrim_alpha();
            if alpha > 0.0 {
                ctx.canvas
                    .fill_rect(container, Color::rgba(0.0, 0.0, 0.0, alpha));
            }
        }

        if self.mode == DialogMode::Sheet {
            let clip = Rect::new(
                container.x,
                container.y + self.top_bar_height,
                container.width,
                (container.height - self.top_bar_height).max(0.),
            );
            ctx.canvas.clipped(clip, |canvas| {
                self.paint_card_moving(&mut Paint { canvas, ..*ctx }, container)
            });
        } else {
            self.paint_card_moving(ctx, container);
        }
    }

    /// The card as it is now on its way in or out: scaled about its middle, lowered and thinned, all of it
    /// visual (what the pointer hits, [`card_rect`](Self::card_rect), [`button_rects`](Self::button_rects) and
    /// [`body_rect`](Self::body_rect) are where the card rests).
    fn paint_card_moving(&self, ctx: &mut Paint<'_>, container: Rect) {
        let (scale, drop, alpha) = self.card_visuals();
        if scale == 1.0 && drop == 0.0 && alpha >= 1.0 {
            self.paint_card(ctx, container);
            return;
        }
        if alpha <= 0.0 {
            return;
        }
        let middle = self.card_rect(ctx.font, container).center();
        let matrix = Affine2::from_scale_angle_translation(
            Vec2::splat(scale),
            0.0,
            middle * (1.0 - scale) + Vec2::new(0.0, drop),
        );
        let (font, theme, bounds, viewport, density) = (ctx.font, ctx.theme, ctx.bounds, ctx.viewport, ctx.scale);
        let (focused, hovered, pressed, enabled) = (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
        ctx.canvas.transformed(matrix, |canvas| {
            canvas.with_opacity(alpha, |canvas| {
                let mut inner = Paint { canvas, font, theme, bounds, viewport, scale: density, focused, hovered, pressed, enabled };
                self.paint_card(&mut inner, container);
            });
        });
    }

    fn paint_card(&self, ctx: &mut Paint<'_>, container: Rect) {
        let t = ctx.theme;
        let card = self.card_rect(ctx.font, container);
        let laid = self.lay(ctx.font, room_in(container));
        paint_ground(ctx, card);

        let x = card.x + DIALOG_PAD;
        let inner = (card.width - DIALOG_PAD * 2.0).max(40.0);
        let bold = ctx.font.semibold();
        let mut y = card.y + DIALOG_PAD;
        for line in &laid.heading {
            let _ = ctx.canvas.text(&bold, line, Vec2::new(x, y), self.heading_px(), t.ink());
            y += ctx.font.line_height(self.heading_px());
        }

        if laid.text_high > laid.seen + 0.5 {
            // As far as the edge of the card, or a letter that leans is cut off.
            let window = Rect::new(card.x, card.y + laid.text, card.width, laid.seen);
            let scrolled = self.scrolled.min(laid.text_high - laid.seen);
            let (font, code_font) = (ctx.font, self.code_font());
            ctx.canvas.clipped(window, |canvas| self.paint_text(canvas, font, &code_font, t, &laid, x, window.y - scrolled, inner));
            let long = (window.height * laid.seen / laid.text_high).max(24.0);
            let at = window.y + (window.height - long) * scrolled / (laid.text_high - laid.seen);
            let thumb = Rect::new(card.right() - SCROLL_W - space::HAIR, at, SCROLL_W, long);
            parts::scroll(ctx.canvas, t, thumb, State::Rest);
        } else {
            self.paint_text(ctx.canvas, ctx.font, &self.code_font(), t, &laid, x, card.y + laid.text, inner);
        }

        parts::rule(ctx.canvas, t, card.x + line::THIN, card.y + laid.foot, card.width - line::THIN * 2.0);
        let rects = self.button_rects(ctx.font, container);
        for (at, rect) in rects.into_iter().enumerate() {
            let state = match () {
                () if self.pressed_button == Some(at) => State::Pressed,
                () => State::over(self.hovered_button == Some(at)),
            };
            let state = state.unless_off(!self.choices[at].enabled || !ctx.enabled);
            let variant = self.variant_of(at);
            parts::button(ctx.canvas, ctx.font, t, rect, self.face_of(at), variant, state);
            // The button in the accent is seen without a ring. Of buttons that look the same one has to say which it is.
            let is_plain = variant != Variant::Primary && self.choices.len() > 1;
            if self.focused_button == at && ctx.focused && (is_plain || ctx.focus_visible()) && state != State::Off {
                parts::ring(ctx.canvas, t, rect, t.radius(corner::BUTTON));
            }
        }
    }

    /// The message and the code below it, from `y` on.
    #[allow(clippy::too_many_arguments)] // all of it is where and how, for the two places that draw it
    fn paint_text(&self, canvas: &mut Canvas, font: &Font, code_font: &Font, t: &Theme, laid: &Laid, x: f32, mut y: f32, inner: f32) {
        if let Some(from) = laid.facts {
            self.paint_facts(canvas, font, t, x, y + from, inner);
        }
        let ink = t.ink();
        for line in &laid.lines {
            let _ = canvas.text(font, line, Vec2::new(x, y), self.text_px(), ink.with_alpha(ink.a * WORDS_STRENGTH));
            y += font.line_height(self.text_px());
        }
        if laid.code.is_empty() {
            return;
        }
        if !laid.lines.is_empty() {
            y += DIALOG_GAP;
        }
        let high = code_font.line_height(self.code_px());
        let ground = Rect::new(x, y, inner, laid.code.len() as f32 * high + CODE_PAD * 2.0);
        canvas.rounded_rect(ground, t.radius(corner::FIELD), t.field());
        for (at, line) in laid.code.iter().enumerate() {
            let from = Vec2::new(ground.x + CODE_PAD, ground.y + CODE_PAD + at as f32 * high);
            let _ = canvas.text(code_font, line, from, self.code_px(), ink);
        }
    }

    fn paint_facts(&self, canvas: &mut Canvas, font: &Font, t: &Theme, x: f32, y: f32, inner: f32) {
        let (px, high) = (self.text_px(), self.fact_high());
        for (at, (name, says)) in self.facts.iter().enumerate() {
            let top = y + at as f32 * high;
            if at > 0 {
                parts::rule(canvas, t, x, top, inner);
            }
            let top = top + (high - font.line_height(px)) / 2.0;
            let says = parts::fit(font, says, px, inner * FACT_SHARE);
            let wide = font.measure(&says, px).x;
            let name = parts::fit(font, name, px, inner - wide - DIALOG_GAP);
            let _ = canvas.text(font, &name, Vec2::new(x, top), px, t.quiet());
            let _ = canvas.text(font, &says, Vec2::new(x + inner - wide, top), px, t.ink());
        }
    }

    pub fn effective_container(&self, bounds: Rect, viewport: Rect) -> Rect {
        if bounds.width >= self.card_width && bounds.height >= 120.0 {
            bounds
        } else if !viewport.is_empty() {
            viewport
        } else {
            bounds
        }
    }
}

fn default_dialog_focus(choices: &[DialogChoice]) -> usize {
    if choices.len() > 1 && !choices[0].risky && choices[0].enabled {
        0
    } else {
        choices.iter().rposition(|c| c.enabled).unwrap_or(0)
    }
}

impl Widget for Dialog {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        if !self.open {
            return None;
        }
        let font = Font::ui();
        let container = self.effective_container(bounds, Rect::ZERO);
        let usual = default_dialog_focus(&self.choices);
        let answers = self.choices.iter().zip(self.button_rects(&font, container)).enumerate().map(|(at, (choice, place))| {
            AccessNode::new(Role::Button, &*choice.label, place)
                .with_keys(if at == usual { ENTER } else { "" })
                .disabled(!choice.enabled)
        });
        // Without a heading the text itself is what it is called.
        let (name, says) = if self.heading.is_empty() { (&self.message, "") } else { (&self.heading, &*self.message) };
        let node = AccessNode::new(Role::AlertDialog, &**name, self.card_rect(&font, container));
        let facts = self.facts.iter().map(|(name, says)| AccessNode::new(Role::Row, &**name, Rect::ZERO).with_value(&**says));
        Some(node.with_value(&*self.code).describing(says).with_children(facts.chain(answers)))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.heading_base = theme.text_size(text::HEAD, TextRole::Heading);
        self.body_base = theme.text_size(text::NAME, TextRole::Body);
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        if !self.open && !self.closing {
            return Vec2::ZERO;
        }
        if available.x > 0.0 && available.y > 0.0 {
            available
        } else {
            self.lay(font, Vec2::new(self.card_width, f32::INFINITY)).size
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.open && !self.closing {
            return;
        }
        let container = self.effective_container(ctx.bounds, ctx.viewport);
        if container == ctx.bounds {
            self.paint_in_container(ctx, container);
        }
    }

    /// A dialog on its way out is there to be seen and takes nothing, not a press, not the pointer's hover.
    fn shields_pointer(&self, modal: bool) -> bool {
        self.closing || (modal && !self.open)
    }

    fn subtree_interactive(&self) -> bool {
        self.open
    }

    fn hit_test_visible(&self) -> bool {
        self.open
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        if !self.open && !self.closing {
            return None;
        }
        let container = self.effective_container(bounds, viewport);
        (container != bounds).then_some(container)
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        if !self.open && !self.closing {
            return;
        }
        let container = self.effective_container(ctx.bounds, ctx.viewport);
        if container != ctx.bounds {
            self.paint_in_container(ctx, container);
        }
    }

    /// Tab steps through the buttons of the dialog itself and stays inside it.
    fn wants_tab(&self) -> bool {
        self.open
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        let hovered = self.hovered_button.or(self.pressed_button)?;
        self.choices
            .get(hovered)
            .is_some_and(|c| c.enabled)
            .then_some(Cursor::Pointer)
    }

    /// Tab goes about the UI before the widget that has the keyboard, and shortcuts are what every widget of a
    /// modal is told first: so the dialog hears which way Tab went while the body has the keyboard, and can say
    /// which button it comes to.
    fn shortcut(&mut self, ctx: &mut EventCtx, event: &Event) {
        if let InputEvent::Key {
            key: Key::Tab,
            down: true,
            ..
        } = &event.event
            && self.open
            && self.body_tab_stops
            && !ctx.focused
            && !event.modifiers.primary()
            && !event.modifiers.alt
        {
            self.tab_direction = Some(!event.modifiers.shift);
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.open && self.intro_pending {
            self.start_intro();
            ctx.redraw();
        }
        if self.step_motion(dt) {
            ctx.redraw();
            if self.motion != DialogMotion::None {
                ctx.redraw_after(0.0);
            }
        }
        if self.closed_pending {
            // Gone, after its way out or at once: the host takes it out of the UI, or hides it, on this
            self.closed_pending = false;
            ctx.emit(Action::Custom("dialog.closed".to_string()));
        }
        // The keyboard comes to the dialog on its default button, unless a press has just picked another, or it
        // came on Tab from the body: then at the end of the buttons that the way it came starts at
        if ctx.focused && !self.had_focus && self.open {
            if self.keep_button_focus {
                self.keep_button_focus = false;
            } else {
                self.focused_button = match self.tab_direction {
                    Some(forward) if self.body_tab_stops => self
                        .ring_start(forward)
                        .unwrap_or_else(|| default_dialog_focus(&self.choices)),
                    _ => default_dialog_focus(&self.choices),
                };
                ctx.redraw();
            }
        }
        if ctx.focused {
            self.tab_direction = None;
        }
        self.had_focus = ctx.focused;
        if let Some(elapsed) = self.shake_elapsed {
            let next = elapsed + dt.clamp(0.0, 0.05);
            if next >= SHAKE_DURATION || Appearance::motion_speed() <= 0. {
                self.shake_elapsed = None;
            } else {
                self.shake_elapsed = Some(next);
            }
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.open || !ctx.enabled {
            return;
        }
        let container = self.effective_container(ctx.bounds, ctx.viewport);
        match &event.event {
            InputEvent::Key {
                key, down: true, ..
            } => match key {
                Key::Escape => {
                    if let Some(outcome) = self.cancel() {
                        self.emit_picked(ctx, outcome, true);
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Enter | Key::KeypadEnter | Key::Space => {
                    if let Some(outcome) = self.pick(self.focused_button) {
                        self.emit_picked(ctx, outcome, false);
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Left => {
                    self.cycle_focus(false);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Right => {
                    self.cycle_focus(true);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                    let line = ctx.font.line_height(self.text_px());
                    let by = if matches!(key, Key::Up | Key::Down) { line * 2.0 } else { line * 8.0 };
                    let by = if matches!(key, Key::Up | Key::PageUp) { -by } else { by };
                    let font = ctx.font.clone();
                    if self.scroll_by(&font, container, by) {
                        ctx.redraw();
                    }
                    ctx.consume();
                }
                Key::Tab => {
                    let forward = !event.modifiers.shift;
                    match self.ring_step(forward) {
                        Some(next) => {
                            self.focused_button = next;
                            ctx.redraw();
                            ctx.consume();
                        }
                        // The end of the buttons, and the body has stops: the UI goes on to them
                        None if self.body_tab_stops => {}
                        // The end of the buttons, and there is nothing else: round to the other end
                        None => {
                            self.cycle_focus(forward);
                            ctx.redraw();
                            ctx.consume();
                        }
                    }
                }
                _ => {}
            },
            InputEvent::Pointer(p) => {
                let rects = self.button_rects(&ctx.font, container);
                let hit_btn = rects.iter().position(|r| r.contains(p.position));
                match p.phase {
                    Phase::Move => {
                        if self.hovered_button != hit_btn {
                            self.hovered_button = hit_btn;
                            ctx.redraw();
                        }
                    }
                    Phase::Down => {
                        self.hovered_button = hit_btn;
                        if let Some(idx) = hit_btn {
                            if self.choices[idx].enabled
                                && (p.button == MouseButton::Left || p.kind != PointerKind::Mouse)
                            {
                                self.pressed_button = Some(idx);
                                self.focused_button = idx;
                                self.keep_button_focus = true;
                                ctx.focus();
                                ctx.capture();
                                ctx.redraw();
                            }
                            ctx.consume();
                            return;
                        }
                        let card = self.card_rect(&ctx.font, container);
                        if card.contains(p.position) {
                            ctx.focus();
                            ctx.consume();
                        } else if self.dismiss_on_outside_press {
                            self.cancelled_outside = true;
                            if let Some(outcome) = self.cancel() {
                                self.emit_picked(ctx, outcome, true);
                            }
                            // The dialog is on its way out and no longer hit: the release of this press is still
                            // its own, it must not go to what is behind
                            ctx.capture();
                            ctx.redraw();
                            ctx.consume();
                        } else if self.dims {
                            ctx.focus();
                            ctx.consume();
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        let pressed = self.pressed_button.take();
                        ctx.release();
                        if p.phase == Phase::Up {
                            if let (Some(idx), Some(hit)) = (pressed, hit_btn) {
                                if idx == hit && self.choices[idx].enabled {
                                    if let Some(outcome) = self.pick(idx) {
                                        self.emit_picked(ctx, outcome, false);
                                    }
                                }
                            }
                        }
                        ctx.redraw();
                        ctx.consume();
                    }
                }
            }
            InputEvent::Scroll(scroll) => {
                let is_over = self.card_rect(&ctx.font, container).contains(event.mouse);
                if is_over && self.scroll_by(&ctx.font, container, -wheel_pixels(scroll)) {
                    ctx.redraw();
                }
                if self.dims || is_over {
                    ctx.consume();
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.open
    }
}

/// Cyclic `< value >` picker control.
///
/// Mirrors C# `Selector`.
#[derive(Clone, Debug)]
pub struct OptionPicker {
    options: Vec<String>,
    index: usize,
    pub enabled: bool,
    text_scale: f32,
    // What the theme says, derived: the size of text at scale 1 and the padding the height is made of
    body_px: f32,
    padding: Insets,
}

impl OptionPicker {
    pub fn new(options: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            options: options.into_iter().map(Into::into).collect(),
            index: 0,
            enabled: true,
            text_scale: 0.0,
            body_px: 14.0,
            padding: Insets::new(12.0, 6.0, 12.0, 6.0),
        }
    }

    /// Make the text bigger or smaller by a factor of the default size (1.0). Zero, or anything that is not a
    /// positive number, is the default (C# `TextScale`, `text_scale` in a layout).
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }

    /// The factor of the default text size, zero for the default.
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    fn text_px(&self) -> f32 {
        if self.text_scale > 0.0 {
            self.body_px * self.text_scale
        } else {
            self.body_px
        }
    }

    pub fn options(&self) -> &[String] {
        &self.options
    }

    pub fn set_options(&mut self, options: impl IntoIterator<Item = impl Into<String>>) {
        self.options = options.into_iter().map(Into::into).collect();
        self.index = if self.options.is_empty() {
            0
        } else {
            self.index.min(self.options.len() - 1)
        };
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn set_index(&mut self, index: usize) {
        if self.options.is_empty() {
            self.index = 0;
        } else {
            self.index = index.min(self.options.len() - 1);
        }
    }

    pub fn value(&self) -> &str {
        self.options
            .get(self.index)
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn set_value(&mut self, value: &str) -> bool {
        if let Some(pos) = self.options.iter().position(|o| o == value) {
            self.index = pos;
            true
        } else {
            false
        }
    }

    pub fn step(&mut self, delta: isize) -> bool {
        if !self.enabled || self.options.len() < 2 || delta == 0 {
            return false;
        }
        let len = self.options.len() as isize;
        let dir = delta.signum();
        self.index = (((self.index as isize + dir) % len + len) % len) as usize;
        true
    }
}

impl Widget for OptionPicker {
    fn theme_changed(&mut self, theme: &Theme) {
        self.body_px = theme.text_size(14.0, TextRole::Body);
        self.padding = theme.button_padding(Insets::new(12.0, 6.0, 12.0, 6.0));
    }

    fn measure(&self, font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(
            220.0,
            (font.line_height(self.text_px()) + self.padding.top + self.padding.bottom).max(32.0),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let t = ctx.theme;
        let active = self.enabled && ctx.enabled;
        let state = State::over(ctx.hovered).unless_off(!active);
        parts::field(ctx.canvas, t, ctx.bounds, true, state);
        if ctx.focus_visible() && active {
            parts::ring(ctx.canvas, t, ctx.bounds, t.radius(corner::FIELD));
        }

        let strength = if active { 1.0 } else { OFF };
        let [arrows, ink] = [t.quiet(), t.ink()].map(|ink| ink.with_alpha(ink.a * strength));
        let area = ctx.bounds;
        let wide = area.height.min(area.width * 0.5);
        let left = Rect::new(area.x, area.y, wide, area.height);
        let right = Rect::new(area.right() - wide, area.y, wide, area.height);
        parts::sign(ctx.canvas, left, Icon::LEFT, icon::ARROW, arrows);
        parts::sign(ctx.canvas, right, Icon::RIGHT, icon::ARROW, arrows);
        let middle = Rect::new(left.right(), area.y, right.x - left.right(), area.height);
        parts::word_in_middle(ctx.canvas, ctx.font, middle, self.value(), self.text_px(), ink);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        let mut stepped = false;
        match &event.event {
            InputEvent::Pointer(p)
                if p.phase == Phase::Up
                    && (p.button == MouseButton::Left || p.kind != PointerKind::Mouse)
                    && ctx.bounds.contains(p.position) =>
            {
                let delta = if p.position.x < ctx.bounds.center().x {
                    -1
                } else {
                    1
                };
                stepped = self.step(delta);
                ctx.focus();
                ctx.consume();
            }
            InputEvent::Pointer(p) if p.phase == Phase::Down && ctx.bounds.contains(p.position) => {
                ctx.focus();
                ctx.consume();
            }
            InputEvent::Key {
                key, down: true, ..
            } => match key {
                // Left and right step it (C# `OnAdjust`), Enter and Space activate it (`OnActivate` steps on); up and
                // down are the navigation's, which a picker that took them would trap
                Key::Left => {
                    stepped = self.step(-1);
                    ctx.consume();
                }
                Key::Right | Key::Enter | Key::KeypadEnter | Key::Space => {
                    stepped = self.step(1);
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
        if stepped {
            ctx.emit(Action::Selected(self.index));
            ctx.emit(Action::Changed);
            ctx.emit(Action::Submitted(self.value().to_string()));
            ctx.redraw();
        }
    }

    fn focusable(&self) -> bool {
        self.enabled && !self.options.is_empty()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        (self.enabled && !self.options.is_empty() && bounds.contains(point))
            .then_some(Cursor::Pointer)
    }
}

/// Converts HSV (`hue` 0..1, `saturation` 0..1, `value` 0..1) into RGB `[0..1; 3]`.
///
/// Mirrors C# `ColorPicker.ToRgb`.
pub fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> [f32; 3] {
    let h = hue - hue.floor();
    let s = saturation.clamp(0.0, 1.0);
    let v = value.clamp(0.0, 1.0);
    let sector = h * 6.0;
    let chroma = v * s;
    let second = chroma * (1.0 - ((sector % 2.0) - 1.0).abs());
    let floor = v - chroma;
    let [r, g, b] = match sector as i32 {
        0 => [chroma, second, 0.0],
        1 => [second, chroma, 0.0],
        2 => [0.0, chroma, second],
        3 => [0.0, second, chroma],
        4 => [second, 0.0, chroma],
        _ => [chroma, 0.0, second],
    };
    [r + floor, g + floor, b + floor]
}

/// Converts RGB `[0..1; 3]` into `(hue, saturation, value)` in `0..=1`.
///
/// Mirrors C# `ColorPicker.ToHsv`.
pub fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let r = r.clamp(0.0, 1.0);
    let g = g.clamp(0.0, 1.0);
    let b = b.clamp(0.0, 1.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let chroma = max - min;
    let hue = if chroma > 0.0 {
        let raw = if max == r {
            ((g - b) / chroma + 6.0) % 6.0
        } else if max == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };
        raw / 6.0
    } else {
        0.0
    };
    let sat = if max > 0.0 { chroma / max } else { 0.0 };
    (hue, sat, max)
}

/// Formats a [`Color`] as `#RRGGBB` when opaque, or `#RRGGBBAA` when translucent.
///
/// Mirrors C# `ColorPicker.ToHex`.
pub fn color_to_hex(color: Color) -> String {
    let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let r = to_byte(color.r);
    let g = to_byte(color.g);
    let b = to_byte(color.b);
    let a = to_byte(color.a);
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// Parses `#RGB`, `#RRGGBB`, or `#RRGGBBAA` (leading `#` optional).
///
/// Mirrors C# `ColorPicker.FromHex`.
pub fn color_from_hex(text: &str) -> Option<Color> {
    let hex = text.trim().trim_start_matches('#');
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let byte = |hi: u8, lo: u8| -> Option<u8> { Some((nibble(hi)? << 4) | nibble(lo)?) };
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => {
            let r = nibble(bytes[0])?;
            let g = nibble(bytes[1])?;
            let b = nibble(bytes[2])?;
            Some(Color::rgb8((r << 4) | r, (g << 4) | g, (b << 4) | b))
        }
        6 => Some(Color::rgb8(
            byte(bytes[0], bytes[1])?,
            byte(bytes[2], bytes[3])?,
            byte(bytes[4], bytes[5])?,
        )),
        8 => Some(Color::rgba8(
            byte(bytes[0], bytes[1])?,
            byte(bytes[2], bytes[3])?,
            byte(bytes[4], bytes[5])?,
            byte(bytes[6], bytes[7])?,
        )),
        _ => None,
    }
}

/// Classifies a color gamut badge (`"HDR"`, `"P3"`, or `"sRGB"`).
pub fn classify_gamut(color: Color) -> &'static str {
    let max = color.r.max(color.g).max(color.b);
    let min = color.r.min(color.g).min(color.b);
    if max > 1.001 {
        "HDR"
    } else if min < -0.001 {
        "P3"
    } else {
        "sRGB"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorZone {
    Shade,
    Hue,
    Alpha,
    Intensity,
    Original,
    Hex,
}

/// Interactive HSVA/HDR color picker with pointer dragging, original swatch compare, and hex input.
///
/// Mirrors C# `ColorPicker`, adding an inline editable hex input field.
#[derive(Clone, Debug)]
pub struct ColorPicker {
    hue: f32,
    saturation: f32,
    brightness: f32,
    alpha: f32,
    intensity: f32,
    pub original: Option<Color>,
    pub show_alpha: bool,
    pub show_intensity: bool,
    pub show_hex: bool,
    pub enabled: bool,
    hex_input: LineInput,
    hex_focused: bool,
    hex_invalid: bool,
    held: Option<ColorZone>,
    /// The factor of the text size the caller asked for, zero for the theme's alone.
    text_scale: f32,
    /// What the theme says, derived: the sizes at scale 1 of the readout, the label and the hex text.
    readout_base: f32,
    label_base: f32,
    hex_base: f32,
}

impl Default for ColorPicker {
    fn default() -> Self {
        Self::new(Color::WHITE)
    }
}

impl ColorPicker {
    pub const DEFAULT_WIDTH: f32 = 360.0;
    pub const MIN_INTENSITY: f32 = 1.0;
    pub const MAX_INTENSITY: f32 = 4.0;
    const SLIDER_H: f32 = 12.0;
    const GAP: f32 = 10.0;
    const COMPARE_W: f32 = 52.0;
    const HEX_ROW_H: f32 = 28.0;
    const HANDLE_R: f32 = 7.0;
    const SLIDER_HANDLE: f32 = 16.0;
    const HDR_READOUT_W: f32 = 70.0;
    const CELL: f32 = 4.0;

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
            hex_input: LineInput::new(color_to_hex(color)),
            hex_focused: false,
            hex_invalid: false,
            held: None,
            text_scale: 0.0,
            readout_base: 11.0,
            label_base: 12.0,
            hex_base: 13.0,
        };
        picker.hex_input.placeholder = "#RRGGBB".to_string();
        picker.set_color(color);
        picker
    }

    /// Make the text bigger or smaller by a factor of the size the theme says (1.0). Zero, or anything that is not a
    /// positive number, is the theme's alone. What is set is kept as it is when the theme changes. The text stays
    /// inside the rows it is in, which do not grow with it.
    pub fn set_text_scale(&mut self, scale: f32) {
        self.text_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            0.0
        };
    }

    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    fn scaled(&self, px: f32, most: f32) -> f32 {
        let px = if self.text_scale > 0.0 {
            px * self.text_scale
        } else {
            px
        };
        px.min(most)
    }

    fn readout_px(&self) -> f32 {
        self.scaled(self.readout_base, Self::SLIDER_HANDLE)
    }

    fn label_px(&self) -> f32 {
        self.scaled(self.label_base, Self::HEX_ROW_H - 6.0)
    }

    fn hex_px(&self) -> f32 {
        self.scaled(self.hex_base, Self::HEX_ROW_H - 6.0)
    }

    pub fn with_original(mut self, original: Option<Color>) -> Self {
        self.original = original;
        self
    }

    pub fn with_alpha(mut self, show_alpha: bool) -> Self {
        self.show_alpha = show_alpha;
        self
    }

    pub fn with_intensity(mut self, show_intensity: bool) -> Self {
        self.show_intensity = show_intensity;
        self
    }

    pub fn with_hex(mut self, show_hex: bool) -> Self {
        self.show_hex = show_hex;
        self
    }

    pub fn color(&self) -> Color {
        let [r, g, b] = hsv_to_rgb(self.hue, self.saturation, self.brightness);
        Color::rgba(
            r * self.intensity,
            g * self.intensity,
            b * self.intensity,
            self.alpha,
        )
    }

    pub fn set_color(&mut self, color: Color) {
        let cur = self.color();
        let diff_sq = (color.r - cur.r).powi(2)
            + (color.g - cur.g).powi(2)
            + (color.b - cur.b).powi(2)
            + (color.a - cur.a).powi(2);
        if diff_sq >= 1e-7 {
            let peak = color.r.max(color.g).max(color.b);
            let (nr, ng, nb) = if peak.is_finite() && peak > 1.001 {
                self.intensity = peak.clamp(Self::MIN_INTENSITY, Self::MAX_INTENSITY);
                (color.r / peak, color.g / peak, color.b / peak)
            } else {
                self.intensity = Self::MIN_INTENSITY;
                (color.r, color.g, color.b)
            };
            let (h, s, v) = rgb_to_hsv(nr, ng, nb);
            if s > 0.0 && v > 0.0 {
                self.hue = h;
            }
            self.saturation = s;
            self.brightness = v;
            self.alpha = color.a.clamp(0.0, 1.0);
        }
        self.sync_hex_from_color();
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

    /// Set the HDR exposure the picked colour is multiplied by, from 1 (SDR) to 4. A number that is not finite is
    /// 1, one out of range the nearest end (C# `Intensity`, `intensity` in a layout).
    pub fn set_intensity(&mut self, intensity: f32) {
        self.intensity = if intensity.is_finite() {
            intensity.clamp(Self::MIN_INTENSITY, Self::MAX_INTENSITY)
        } else {
            Self::MIN_INTENSITY
        };
        self.sync_hex_from_color();
    }

    pub fn hex(&self) -> String {
        color_to_hex(self.color())
    }

    pub fn hex_text(&self) -> &str {
        &self.hex_input.text
    }

    pub fn set_hex(&mut self, text: &str) -> bool {
        if let Some(c) = color_from_hex(text) {
            self.set_color(c);
            self.hex_invalid = false;
            true
        } else {
            self.hex_invalid = true;
            false
        }
    }

    pub fn is_dragging(&self) -> bool {
        matches!(
            self.held,
            Some(ColorZone::Shade | ColorZone::Hue | ColorZone::Alpha | ColorZone::Intensity)
        )
    }

    pub fn is_hex_focused(&self) -> bool {
        self.hex_focused
    }

    pub fn is_hex_invalid(&self) -> bool {
        self.hex_invalid
    }

    pub fn gamut_label(&self) -> &'static str {
        classify_gamut(self.color())
    }

    fn shows_hdr_row(&self) -> bool {
        self.show_intensity
            || self.intensity > 1.001
            || self.original.is_some_and(|o| o.r.max(o.g).max(o.b) > 1.001)
    }

    fn slider_count(&self) -> usize {
        1 + usize::from(self.show_alpha) + usize::from(self.shows_hdr_row())
    }

    fn sliders_height(&self) -> f32 {
        let count = self.slider_count() as f32;
        Self::SLIDER_H * count + Self::GAP * (count - 1.0)
    }

    fn band_height(&self) -> f32 {
        self.sliders_height().max(28.0)
    }

    fn footer_height(&self) -> f32 {
        let hex_h = if self.show_hex {
            Self::GAP + Self::HEX_ROW_H
        } else {
            0.0
        };
        Self::GAP + self.band_height() + hex_h
    }

    pub fn shade_bounds(&self, bounds: Rect) -> Rect {
        let h = (bounds.height - self.footer_height()).max(40.0);
        Rect::new(bounds.x, bounds.y, bounds.width.max(40.0), h)
    }

    fn band_rect(&self, bounds: Rect) -> Rect {
        let shade = self.shade_bounds(bounds);
        Rect::new(
            bounds.x,
            shade.bottom() + Self::GAP,
            bounds.width,
            self.band_height(),
        )
    }

    fn sliders_rect(&self, bounds: Rect) -> Rect {
        let band = self.band_rect(bounds);
        let inset = Self::SLIDER_HANDLE * 0.5;
        let w = (band.width - Self::COMPARE_W - Self::GAP - inset * 2.0).max(24.0);
        Rect::new(band.x + inset, band.y, w, band.height)
    }

    pub fn hue_bounds(&self, bounds: Rect) -> Rect {
        let sliders = self.sliders_rect(bounds);
        let top = sliders.center().y - self.sliders_height() * 0.5;
        Rect::new(sliders.x, top, sliders.width, Self::SLIDER_H)
    }

    pub fn alpha_bounds(&self, bounds: Rect) -> Option<Rect> {
        if !self.show_alpha {
            return None;
        }
        let hue = self.hue_bounds(bounds);
        Some(Rect::new(
            hue.x,
            hue.bottom() + Self::GAP,
            hue.width,
            Self::SLIDER_H,
        ))
    }

    pub fn intensity_bounds(&self, bounds: Rect) -> Option<Rect> {
        if !self.shows_hdr_row() {
            return None;
        }
        let above = self
            .alpha_bounds(bounds)
            .unwrap_or_else(|| self.hue_bounds(bounds));
        let w = (above.width - Self::HDR_READOUT_W).max(Self::SLIDER_H);
        Some(Rect::new(
            above.x,
            above.bottom() + Self::GAP,
            w,
            Self::SLIDER_H,
        ))
    }

    pub fn swatch_bounds(&self, bounds: Rect) -> Rect {
        let band = self.band_rect(bounds);
        Rect::new(
            (band.right() - Self::COMPARE_W).max(band.x),
            band.y,
            Self::COMPARE_W.min(band.width),
            band.height,
        )
    }

    pub fn original_bounds(&self, bounds: Rect) -> Option<Rect> {
        self.original?;
        let swatch = self.swatch_bounds(bounds);
        Some(Rect::new(
            swatch.center().x,
            swatch.y,
            swatch.width * 0.5,
            swatch.height,
        ))
    }

    /// The part of the hex row the text is typed in, after its label.
    fn hex_box(&self, bounds: Rect) -> Option<Rect> {
        self.hex_bounds(bounds)
            .map(|r| Rect::new(r.x + 40.0, r.y, (r.width - 40.0).max(40.0), r.height))
    }

    /// Where the caret of the hex field is while it has the keyboard, for the input method.
    fn ime_area(&self, bounds: Rect, font: &Font) -> Option<Rect> {
        if !self.hex_focused {
            return None;
        }
        let hex_box = self.hex_box(bounds)?;
        Some(self.hex_input.caret_rect(hex_box, font, self.hex_px()))
    }

    pub fn hex_bounds(&self, bounds: Rect) -> Option<Rect> {
        if !self.show_hex {
            return None;
        }
        let band = self.band_rect(bounds);
        Some(Rect::new(
            bounds.x,
            band.bottom() + Self::GAP,
            bounds.width,
            Self::HEX_ROW_H,
        ))
    }

    fn sync_hex_from_color(&mut self) {
        self.hex_input.set_text(self.hex());
        self.hex_invalid = false;
    }

    fn update_from_pointer(&mut self, bounds: Rect, pos: Vec2) -> bool {
        let before = self.color();
        let hue_before = self.hue;
        match self.held {
            Some(ColorZone::Shade) => {
                let shade = self.shade_bounds(bounds);
                self.saturation = if shade.width > 0.0 {
                    ((pos.x - shade.x) / shade.width).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                self.brightness = if shade.height > 0.0 {
                    (1.0 - (pos.y - shade.y) / shade.height).clamp(0.0, 1.0)
                } else {
                    0.0
                };
            }
            Some(ColorZone::Hue) => {
                let hue = self.hue_bounds(bounds);
                self.hue = if hue.width > 0.0 {
                    ((pos.x - hue.x) / hue.width).clamp(0.0, 0.999)
                } else {
                    0.0
                };
            }
            Some(ColorZone::Alpha) => {
                if let Some(alpha) = self.alpha_bounds(bounds) {
                    self.alpha = if alpha.width > 0.0 {
                        ((pos.x - alpha.x) / alpha.width).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                }
            }
            Some(ColorZone::Intensity) => {
                if let Some(hdr) = self.intensity_bounds(bounds) {
                    let t = if hdr.width > 0.0 {
                        ((pos.x - hdr.x) / hdr.width).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    self.intensity =
                        Self::MIN_INTENSITY + t * (Self::MAX_INTENSITY - Self::MIN_INTENSITY);
                }
            }
            Some(ColorZone::Original) => {
                if let Some(orig) = self.original {
                    self.set_color(orig);
                }
            }
            _ => return false,
        }
        let changed = self.color() != before || self.hue != hue_before;
        if changed {
            self.sync_hex_from_color();
        }
        changed
    }
}

impl Widget for ColorPicker {
    fn theme_changed(&mut self, theme: &Theme) {
        self.readout_base = theme.text_size(11.0, TextRole::Caption);
        self.label_base = theme.text_size(12.0, TextRole::Caption);
        self.hex_base = theme.text_size(13.0, TextRole::Body);
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        let mut h = 230.0;
        if self.shows_hdr_row() {
            h += Self::SLIDER_H + Self::GAP;
        }
        if self.show_hex {
            h += Self::HEX_ROW_H + Self::GAP;
        }
        Vec2::new(Self::DEFAULT_WIDTH, h)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let t = ctx.theme;
        let alpha_tint = if self.enabled && ctx.enabled {
            1.0
        } else {
            0.45
        };
        let solid = hsv_to_rgb(self.hue, self.saturation, self.brightness);
        let solid_col = Color::rgba(solid[0], solid[1], solid[2], alpha_tint);
        let edge = if t.border.a > 0.0 {
            t.border
        } else {
            t.text.with_alpha(0.25)
        };

        // 1. 2D Saturation/Brightness field (Y-down: top = brightness 1.0, bottom = 0.0).
        let shade = self.shade_bounds(ctx.bounds);
        let cols = (shade.width / Self::CELL).ceil().max(1.0) as usize;
        let rows = (shade.height / Self::CELL).ceil().max(1.0) as usize;
        let cw = shade.width / cols as f32;
        let ch = shade.height / rows as f32;
        let inv_c = if cols <= 1 {
            0.0
        } else {
            1.0 / (cols - 1) as f32
        };
        let inv_r = if rows <= 1 {
            0.0
        } else {
            1.0 / (rows - 1) as f32
        };
        ctx.canvas.clipped(shade, |c| {
            for r in 0..rows {
                let v = if rows <= 1 {
                    0.5
                } else {
                    1.0 - r as f32 * inv_r
                };
                let y = shade.y + r as f32 * ch;
                for col_i in 0..cols {
                    let s = if cols <= 1 { 0.5 } else { col_i as f32 * inv_c };
                    let x = shade.x + col_i as f32 * cw;
                    let [cr, cg, cb] = hsv_to_rgb(self.hue, s, v);
                    c.fill_rect(
                        Rect::new(x, y, cw + 0.5, ch + 0.5),
                        Color::rgba(cr, cg, cb, alpha_tint),
                    );
                }
            }
        });
        ctx.canvas.stroke_rect(shade, 4.0, 1.0, edge);

        // Field handle.
        let inset = (Self::HANDLE_R + 1.0).min(shade.width.min(shade.height) * 0.5);
        let handle_pos = Vec2::new(
            shade.x + inset + self.saturation * (shade.width - inset * 2.0).max(0.0),
            shade.y + inset + (1.0 - self.brightness) * (shade.height - inset * 2.0).max(0.0),
        );
        ctx.canvas.circle(
            handle_pos,
            Self::HANDLE_R + 1.0,
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        ctx.canvas.circle(handle_pos, Self::HANDLE_R, Color::WHITE);
        ctx.canvas
            .circle(handle_pos, (Self::HANDLE_R - 2.5).max(1.0), solid_col);

        // 2. Hue slider.
        let hue_r = self.hue_bounds(ctx.bounds);
        let hue_cols = (hue_r.width / Self::CELL).ceil().max(1.0) as usize;
        let hw = hue_r.width / hue_cols as f32;
        let inv_h = if hue_cols <= 1 {
            0.0
        } else {
            1.0 / (hue_cols - 1) as f32
        };
        ctx.canvas.clipped(hue_r, |c| {
            for i in 0..hue_cols {
                let h = if hue_cols <= 1 { 0.5 } else { i as f32 * inv_h };
                let [hr, hg, hb] = hsv_to_rgb(h, 1.0, 1.0);
                c.fill_rect(
                    Rect::new(hue_r.x + i as f32 * hw, hue_r.y, hw + 0.5, hue_r.height),
                    Color::rgba(hr, hg, hb, alpha_tint),
                );
            }
        });
        ctx.canvas.stroke_rect(hue_r, 3.0, 1.0, edge);
        let [hr, hg, hb] = hsv_to_rgb(self.hue, 1.0, 1.0);
        paint_slider_handle(
            ctx.canvas,
            hue_r,
            self.hue,
            Color::rgba(hr, hg, hb, alpha_tint),
        );

        // 3. Alpha slider.
        if let Some(alpha_r) = self.alpha_bounds(ctx.bounds) {
            draw_checkerboard(ctx.canvas, alpha_r, 5.0, alpha_tint);
            ctx.canvas.gradient(
                alpha_r,
                3.0,
                Color::rgba(solid[0], solid[1], solid[2], 0.0),
                Color::rgba(solid[0], solid[1], solid[2], alpha_tint),
                true,
            );
            ctx.canvas.stroke_rect(alpha_r, 3.0, 1.0, edge);
            paint_slider_handle(
                ctx.canvas,
                alpha_r,
                self.alpha,
                Color::rgba(solid[0], solid[1], solid[2], self.alpha * alpha_tint),
            );
        }

        // 4. Optional HDR intensity slider + gamut readout.
        if let Some(hdr_r) = self.intensity_bounds(ctx.bounds) {
            let start = Color::rgba(solid[0], solid[1], solid[2], alpha_tint);
            let end = Color::rgba(
                solid[0] * Self::MAX_INTENSITY,
                solid[1] * Self::MAX_INTENSITY,
                solid[2] * Self::MAX_INTENSITY,
                alpha_tint,
            );
            ctx.canvas.gradient(hdr_r, 3.0, start, end, true);
            ctx.canvas.stroke_rect(hdr_r, 3.0, 1.0, edge);
            let t_int = (self.intensity - Self::MIN_INTENSITY)
                / (Self::MAX_INTENSITY - Self::MIN_INTENSITY);
            paint_slider_handle(
                ctx.canvas,
                hdr_r,
                t_int,
                self.color().with_alpha(alpha_tint),
            );

            let readout_r = Rect::new(
                hdr_r.right() + 6.0,
                hdr_r.y - 2.0,
                Self::HDR_READOUT_W,
                hdr_r.height + 4.0,
            );
            let label = format!("{} {:.1}x", self.gamut_label(), self.intensity);
            let readout_col = if self.intensity > 1.001 {
                t.accent
            } else {
                t.quiet()
            };
            draw_left_text(
                ctx.canvas,
                ctx.font,
                &label,
                readout_r,
                self.readout_px(),
                readout_col.with_alpha(readout_col.a * alpha_tint),
            );
        }

        // 5. Swatch (current vs original).
        let swatch = self.swatch_bounds(ctx.bounds);
        draw_checkerboard(ctx.canvas, swatch, 6.0, alpha_tint);
        let cur_col = self.color();
        let cur_drawn = Color::rgba(cur_col.r, cur_col.g, cur_col.b, cur_col.a * alpha_tint);
        if let Some(orig_r) = self.original_bounds(ctx.bounds) {
            let now_r = Rect::new(swatch.x, swatch.y, swatch.width * 0.5, swatch.height);
            ctx.canvas.fill_rect(now_r, cur_drawn);
            if let Some(orig) = self.original {
                ctx.canvas.fill_rect(
                    orig_r,
                    Color::rgba(orig.r, orig.g, orig.b, orig.a * alpha_tint),
                );
            }
        } else {
            ctx.canvas.fill_rect(swatch, cur_drawn);
        }
        ctx.canvas.stroke_rect(swatch, 3.0, 1.0, edge);

        // 6. Hex input row.
        if let Some(hex_r) = self.hex_bounds(ctx.bounds) {
            let label_w = 34.0;
            let label_r = Rect::new(hex_r.x, hex_r.y, label_w, hex_r.height);
            draw_left_text(
                ctx.canvas,
                ctx.font,
                "Hex",
                label_r,
                self.label_px(),
                t.quiet(),
            );
            let box_r = Rect::new(
                hex_r.x + label_w + 6.0,
                hex_r.y,
                (hex_r.width - label_w - 6.0).max(40.0),
                hex_r.height,
            );
            let mut input = self.hex_input.clone();
            input.paint(
                ctx.canvas,
                ctx.font,
                t,
                box_r,
                self.hex_px(),
                ctx.focused && self.hex_focused,
                self.hex_invalid,
            );
        }

        if ctx.focus_visible() && !self.hex_focused && self.enabled && ctx.enabled {
            parts::ring(ctx.canvas, t, ctx.bounds, t.radius(corner::FIELD));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        let bounds = ctx.bounds;
        match &event.event {
            InputEvent::Pointer(p) => match p.phase {
                Phase::Down if p.button == MouseButton::Left || p.kind != PointerKind::Mouse => {
                    let reach = (Self::SLIDER_HANDLE - Self::SLIDER_H) * 0.5;
                    let hex_box = self.hex_box(bounds);
                    if let Some(hr) = hex_box {
                        if hr.contains(p.position) {
                            self.hex_focused = true;
                            self.held = Some(ColorZone::Hex);
                            self.hex_input.handle_pointer_down(
                                hr,
                                p.position,
                                &ctx.font,
                                self.hex_px(),
                            );
                            ctx.focus();
                            // Capture so the release arrives even outside the picker.
                            ctx.capture();
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }
                    }

                    self.hex_focused = false;
                    let zone = if self.shade_bounds(bounds).contains(p.position) {
                        Some(ColorZone::Shade)
                    } else if self.hue_bounds(bounds).expand(reach).contains(p.position) {
                        Some(ColorZone::Hue)
                    } else if self
                        .alpha_bounds(bounds)
                        .is_some_and(|r| r.expand(reach).contains(p.position))
                    {
                        Some(ColorZone::Alpha)
                    } else if self
                        .intensity_bounds(bounds)
                        .is_some_and(|r| r.expand(reach).contains(p.position))
                    {
                        Some(ColorZone::Intensity)
                    } else if self
                        .original_bounds(bounds)
                        .is_some_and(|r| r.contains(p.position))
                    {
                        Some(ColorZone::Original)
                    } else {
                        None
                    };
                    if let Some(z) = zone {
                        self.held = Some(z);
                        ctx.focus();
                        ctx.capture();
                        if self.update_from_pointer(bounds, p.position) {
                            ctx.emit(Action::Changed);
                        }
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Phase::Move => {
                    if self.held.is_some()
                        && !matches!(self.held, Some(ColorZone::Original | ColorZone::Hex))
                    {
                        if self.update_from_pointer(bounds, p.position) {
                            ctx.emit(Action::Changed);
                        }
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Phase::Up | Phase::Cancel => {
                    if self.held.take().is_some() {
                        ctx.release();
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                _ => {}
            },
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. }
                if self.hex_focused =>
            {
                let outcome = self
                    .hex_input
                    .handle_event(ctx, event, |c| c == '#' || c.is_ascii_hexdigit());
                if outcome == LineKeyOutcome::Composing {
                    ctx.redraw();
                    ctx.consume();
                } else if outcome == LineKeyOutcome::Edited {
                    let parsed = color_from_hex(&self.hex_input.text);
                    if let Some(c) = parsed {
                        self.hex_invalid = false;
                        // Keep typed text intact while updating color channels.
                        let saved = self.hex_input.text.clone();
                        let caret = self.hex_input.caret;
                        self.set_color(c);
                        self.hex_input.text = saved;
                        self.hex_input.caret = caret;
                        ctx.emit(Action::Changed);
                    } else {
                        self.hex_invalid = !self.hex_input.text.trim().is_empty();
                    }
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                if self.hex_focused {
                    let outcome = self
                        .hex_input
                        .handle_event(ctx, event, |c| c == '#' || c.is_ascii_hexdigit());
                    match outcome {
                        LineKeyOutcome::Edited => {
                            if let Some(c) = color_from_hex(&self.hex_input.text) {
                                self.hex_invalid = false;
                                let saved = self.hex_input.text.clone();
                                let caret = self.hex_input.caret;
                                self.set_color(c);
                                self.hex_input.text = saved;
                                self.hex_input.caret = caret;
                                ctx.emit(Action::Changed);
                            } else {
                                self.hex_invalid = !self.hex_input.text.trim().is_empty();
                            }
                            ctx.redraw();
                            ctx.consume();
                        }
                        LineKeyOutcome::Submitted => {
                            if let Some(c) = color_from_hex(&self.hex_input.text) {
                                self.set_color(c);
                                self.hex_invalid = false;
                                ctx.emit(Action::Changed);
                                ctx.emit(Action::Submitted(self.hex()));
                            } else {
                                self.hex_invalid = true;
                            }
                            ctx.redraw();
                            ctx.consume();
                        }
                        LineKeyOutcome::Cancelled => {
                            self.sync_hex_from_color();
                            self.hex_focused = false;
                            ctx.redraw();
                            ctx.consume();
                        }
                        LineKeyOutcome::Copied
                        | LineKeyOutcome::Moved
                        | LineKeyOutcome::Composing
                        | LineKeyOutcome::None => {
                            ctx.redraw();
                            ctx.consume();
                        }
                    }
                    return;
                }

                let step = 0.04;
                let mut changed = false;
                match key {
                    Key::Left => {
                        if event.modifiers.shift {
                            self.hue = (self.hue - step).rem_euclid(1.0).min(0.999);
                        } else if event.modifiers.alt && self.show_alpha {
                            self.alpha = (self.alpha - step).clamp(0.0, 1.0);
                        } else {
                            self.saturation = (self.saturation - step).clamp(0.0, 1.0);
                        }
                        changed = true;
                    }
                    Key::Right => {
                        if event.modifiers.shift {
                            self.hue = (self.hue + step).rem_euclid(1.0).min(0.999);
                        } else if event.modifiers.alt && self.show_alpha {
                            self.alpha = (self.alpha + step).clamp(0.0, 1.0);
                        } else {
                            self.saturation = (self.saturation + step).clamp(0.0, 1.0);
                        }
                        changed = true;
                    }
                    Key::Up => {
                        self.brightness = (self.brightness + step).clamp(0.0, 1.0);
                        changed = true;
                    }
                    Key::Down => {
                        self.brightness = (self.brightness - step).clamp(0.0, 1.0);
                        changed = true;
                    }
                    Key::H if self.show_hex => {
                        self.hex_focused = true;
                        self.hex_input.select_all();
                        ctx.redraw();
                        ctx.consume();
                    }
                    Key::Enter | Key::KeypadEnter => {
                        ctx.emit(Action::Submitted(self.hex()));
                        ctx.consume();
                    }
                    Key::Escape => {
                        ctx.emit(Action::Custom("color_picker.cancel".to_string()));
                        ctx.consume();
                    }
                    _ => {}
                }
                if changed {
                    self.sync_hex_from_color();
                    ctx.emit(Action::Changed);
                    ctx.redraw();
                    ctx.consume();
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn accepts_text(&self) -> bool {
        self.enabled && self.hex_focused
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.enabled {
            return None;
        }
        match self.held {
            Some(ColorZone::Hex) => return Some(Cursor::Text),
            Some(ColorZone::Shade) => return Some(Cursor::Crosshair),
            Some(ColorZone::Original) => return Some(Cursor::Pointer),
            Some(_) => return Some(Cursor::Grabbing),
            None => {}
        }
        let reach = (Self::SLIDER_HANDLE - Self::SLIDER_H) * 0.5;
        if self.hex_box(bounds).is_some_and(|r| r.contains(point)) {
            Some(Cursor::Text)
        } else if self.shade_bounds(bounds).contains(point) {
            Some(Cursor::Crosshair)
        } else if self.hue_bounds(bounds).expand(reach).contains(point)
            || self
                .alpha_bounds(bounds)
                .is_some_and(|r| r.expand(reach).contains(point))
            || self
                .intensity_bounds(bounds)
                .is_some_and(|r| r.expand(reach).contains(point))
        {
            Some(Cursor::Grab)
        } else if self
            .original_bounds(bounds)
            .is_some_and(|r| r.contains(point))
        {
            Some(Cursor::Pointer)
        } else {
            None
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.focused && self.hex_focused {
            self.hex_focused = false;
            ctx.redraw();
        }
        if self.enabled && self.hex_focused {
            if let Some(area) = self.ime_area(ctx.bounds, &ctx.font) {
                ctx.set_ime_area(area);
            }
        }
    }
}

fn paint_slider_handle(canvas: &mut Canvas, slider: Rect, t: f32, fill: Color) {
    let t = t.clamp(0.0, 1.0);
    let center = Vec2::new(slider.x + t * slider.width, slider.center().y);
    let r = ColorPicker::SLIDER_HANDLE * 0.5;
    canvas.circle(center, r + 1.0, Color::rgba(0.0, 0.0, 0.0, 0.45));
    canvas.circle(center, r, Color::WHITE);
    canvas.circle(center, (r - 2.5).max(1.0), fill);
}

/// Modal or popup dialog hosting a [`ColorPicker`] with Apply / Cancel and Escape / Enter behavior.
#[derive(Clone, Debug)]
pub struct ColorPickerDialog {
    title: String,
    picker: ColorPicker,
    original: Color,
    mode: DialogMode,
    open: bool,
    confirmed: Option<Color>,
    cancelled_outside: bool,
    hovered_button: Option<usize>,
    pressed_button: Option<usize>,
    /// What Tab has stopped on: 0 the picker, 1 OK, 2 Cancel.
    focus_part: usize,
    /// Where the picker was last painted, for the cursor.
    last_picker: std::cell::Cell<Rect>,
    /// What the theme says, derived: the size of the title and of the labels of the buttons.
    title_px: f32,
    button_px: f32,
}

impl ColorPickerDialog {
    pub fn new(title: impl Into<String>, initial: Color) -> Self {
        Self {
            title: title.into(),
            picker: ColorPicker::new(initial).with_original(Some(initial)),
            original: initial,
            mode: DialogMode::Modal,
            open: true,
            confirmed: None,
            cancelled_outside: false,
            hovered_button: None,
            pressed_button: None,
            focus_part: 0,
            last_picker: std::cell::Cell::new(Rect::ZERO),
            title_px: text::HEAD,
            button_px: text::NAME,
        }
    }

    pub fn popup(title: impl Into<String>, initial: Color) -> Self {
        Self {
            mode: DialogMode::Popup,
            ..Self::new(title, initial)
        }
    }

    pub fn picker(&self) -> &ColorPicker {
        &self.picker
    }

    pub fn picker_mut(&mut self) -> &mut ColorPicker {
        &mut self.picker
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn confirmed_color(&self) -> Option<Color> {
        self.confirmed
    }

    pub fn cancelled_outside(&self) -> bool {
        self.cancelled_outside
    }

    pub fn confirm(&mut self) -> Color {
        let color = self.picker.color();
        self.confirmed = Some(color);
        self.open = false;
        color
    }

    pub fn cancel(&mut self) {
        self.picker.set_color(self.original);
        self.confirmed = None;
        self.open = false;
    }

    /// Moves what Tab is on one stop on: the picker, its hex field when it has one, OK, Cancel, round.
    fn step_focus(&mut self, backward: bool) {
        let hex = usize::from(self.picker.show_hex);
        let stops = 3 + hex;
        let at = match self.focus_part {
            0 if self.picker.hex_focused => 1,
            0 => 0,
            part => part + hex,
        };
        let next = if backward {
            (at + stops - 1) % stops
        } else {
            (at + 1) % stops
        };
        self.picker.hex_focused = false;
        match next {
            0 => self.focus_part = 0,
            1 if hex == 1 => {
                self.focus_part = 0;
                self.picker.hex_focused = true;
                self.picker.hex_input.select_all();
            }
            stop => self.focus_part = stop - hex,
        }
    }

    pub fn card_rect(&self, font: &Font, viewport: Rect) -> Rect {
        let p_size = self.picker.measure(font, viewport.size());
        let w = p_size.x + DIALOG_PAD * 2.0;
        let title_h = font.line_height(self.title_px);
        let h = DIALOG_PAD * 2.0 + title_h + p_size.y + DIALOG_GAP * 2.0 + height::BUTTON;
        Rect::new(
            viewport.x + (viewport.width - w) * 0.5,
            viewport.y + (viewport.height - h) * 0.5,
            w,
            h,
        )
    }

    pub fn picker_rect(&self, font: &Font, card: Rect) -> Rect {
        let title_h = font.line_height(self.title_px);
        let p_size = self.picker.measure(font, card.size());
        Rect::new(
            card.x + DIALOG_PAD,
            card.y + DIALOG_PAD + title_h + DIALOG_GAP,
            p_size.x,
            p_size.y,
        )
    }

    pub fn button_rects(&self, card: Rect) -> [Rect; 2] {
        let y = card.bottom() - DIALOG_PAD - height::BUTTON;
        let ok = Rect::new(card.right() - DIALOG_PAD - BUTTON_W, y, BUTTON_W, height::BUTTON);
        let cancel = Rect::new(ok.x - BUTTON_GAP - BUTTON_W, y, BUTTON_W, height::BUTTON);
        [ok, cancel]
    }
}

impl Widget for ColorPickerDialog {
    fn theme_changed(&mut self, theme: &Theme) {
        self.title_px = theme.text_size(text::HEAD, TextRole::Heading);
        self.button_px = theme.text_size(14.0, TextRole::Body);
        // The picker inside is not in the tree of the UI, so it is told here
        self.picker.theme_changed(theme);
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        if !self.open {
            return Vec2::ZERO;
        }
        if available.x > 0.0 && available.y > 0.0 {
            available
        } else {
            let p = self.picker.measure(font, available);
            Vec2::new(p.x + 32.0, p.y + 96.0)
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.open {
            return;
        }
        let t = ctx.theme;
        if self.mode != DialogMode::Popup {
            ctx.canvas
                .fill_rect(ctx.bounds, Color::rgba(0.0, 0.0, 0.0, SCRIM_ALPHA));
        }
        let card = self.card_rect(ctx.font, ctx.bounds);
        paint_ground(ctx, card);
        let _ = ctx.canvas.text(
            &ctx.font.semibold(),
            &self.title,
            Vec2::new(card.x + DIALOG_PAD, card.y + DIALOG_PAD),
            self.title_px,
            t.text,
        );

        let picker_r = self.picker_rect(ctx.font, card);
        self.last_picker.set(picker_r);
        let mut child_paint = Paint {
            canvas: ctx.canvas,
            font: ctx.font,
            theme: ctx.theme,
            bounds: picker_r,
            viewport: ctx.viewport,
            scale: ctx.scale,
            focused: ctx.focused,
            hovered: ctx.hovered,
            pressed: ctx.pressed,
            enabled: ctx.enabled,
        };
        self.picker.paint(&mut child_paint);

        let [ok_r, cancel_r] = self.button_rects(card);
        let labels = ["OK", "Cancel"];
        for (idx, (rect, label)) in [ok_r, cancel_r].into_iter().zip(labels).enumerate() {
            let variant = if idx == 0 { Variant::Primary } else { Variant::Secondary };
            let state = if self.pressed_button == Some(idx) { State::Pressed } else { State::over(self.hovered_button == Some(idx)) };
            let face = Face { px: self.button_px, ..Face::text(label) };
            paint_button(ctx, rect, face, variant, state.unless_off(!ctx.enabled), self.focus_part == idx + 1);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.open || !ctx.enabled {
            return;
        }
        let card = self.card_rect(&ctx.font, ctx.bounds);
        let picker_r = self.picker_rect(&ctx.font, card);
        let [ok_r, cancel_r] = self.button_rects(card);

        if let InputEvent::Key {
            key, down: true, ..
        } = &event.event
        {
            if *key == Key::Tab {
                self.step_focus(event.modifiers.shift);
                ctx.redraw();
                ctx.consume();
                return;
            }
            if self.focus_part != 0 {
                // The keys belong to the button Tab is on, not to the picker behind it.
                match key {
                    Key::Left | Key::Right => {
                        self.focus_part = 3 - self.focus_part;
                    }
                    Key::Enter | Key::KeypadEnter | Key::Space => {
                        if self.focus_part == 1 {
                            let c = self.confirm();
                            ctx.emit(Action::Submitted(color_to_hex(c)));
                        } else {
                            self.cancel();
                            ctx.emit(Action::Custom("color_picker_dialog.cancel".to_string()));
                        }
                    }
                    Key::Escape => {
                        self.cancel();
                        ctx.emit(Action::Custom("color_picker_dialog.cancel".to_string()));
                    }
                    _ => {}
                }
                ctx.redraw();
                ctx.consume();
                return;
            }
        }

        if let InputEvent::Pointer(p) = &event.event {
            let hit_btn = if ok_r.contains(p.position) {
                Some(0)
            } else if cancel_r.contains(p.position) {
                Some(1)
            } else {
                None
            };
            match p.phase {
                Phase::Move if !self.picker.is_dragging() => {
                    if self.hovered_button != hit_btn {
                        self.hovered_button = hit_btn;
                        ctx.redraw();
                    }
                }
                Phase::Down if !self.picker.is_dragging() => {
                    if let Some(idx) = hit_btn {
                        self.pressed_button = Some(idx);
                        self.focus_part = idx + 1;
                        self.picker.hex_focused = false;
                        ctx.focus();
                        ctx.capture();
                        ctx.redraw();
                        ctx.consume();
                        return;
                    }
                    if picker_r.contains(p.position) {
                        self.focus_part = 0;
                    }
                    if !card.contains(p.position) {
                        if self.mode == DialogMode::Popup {
                            self.cancelled_outside = true;
                            self.cancel();
                            ctx.emit(Action::Custom("color_picker_dialog.cancel".to_string()));
                            // Its release is its own, as it is no longer there to be hit
                            ctx.capture();
                            ctx.redraw();
                        }
                        ctx.consume();
                        return;
                    }
                }
                Phase::Up | Phase::Cancel if self.pressed_button.is_some() => {
                    let pressed = self.pressed_button.take();
                    ctx.release();
                    if p.phase == Phase::Up && pressed == hit_btn {
                        if hit_btn == Some(0) {
                            let c = self.confirm();
                            ctx.emit(Action::Submitted(color_to_hex(c)));
                        } else if hit_btn == Some(1) {
                            self.cancel();
                            ctx.emit(Action::Custom("color_picker_dialog.cancel".to_string()));
                        }
                    }
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                _ => {}
            }
        }

        // Delegate to embedded ColorPicker using its sub-bounds.
        let mut child_ctx = EventCtx::new(
            picker_r,
            ctx.viewport,
            ctx.focused,
            picker_r.contains(event.mouse),
            ctx.pressed,
            ctx.enabled,
            ctx.font.clone(),
        );
        self.picker.event(&mut child_ctx, event);
        let child_actions = child_ctx.take_actions();
        let consumed = child_ctx.consumed();
        if child_ctx.wants_focus() {
            ctx.focus();
        }
        match child_ctx.capture_request() {
            Some(true) => ctx.capture(),
            Some(false) => ctx.release(),
            None => {}
        }
        if child_ctx.needs_redraw() {
            ctx.redraw();
        }
        if let Some(clip) = child_ctx.take_clipboard() {
            ctx.copy_text(clip);
        }
        for action in child_actions {
            match action {
                Action::Submitted(_) => {
                    let c = self.confirm();
                    ctx.emit(Action::Submitted(color_to_hex(c)));
                    ctx.consume();
                    return;
                }
                Action::Custom(ref tag) if tag == "color_picker.cancel" => {
                    self.cancel();
                    ctx.emit(Action::Custom("color_picker_dialog.cancel".to_string()));
                    ctx.consume();
                    return;
                }
                other => ctx.emit(other),
            }
        }
        if consumed {
            ctx.consume();
            return;
        }
        // The card is solid: a press, release or wheel on its title or padding must not reach
        // whatever is behind it.
        let on_card = match &event.event {
            InputEvent::Pointer(p) => {
                matches!(p.phase, Phase::Down | Phase::Up) && card.contains(p.position)
            }
            InputEvent::Scroll(_) => card.contains(event.mouse),
            _ => false,
        };
        if on_card {
            ctx.consume();
            return;
        }

        if let InputEvent::Key {
            key, down: true, ..
        } = &event.event
        {
            match key {
                Key::Escape => {
                    self.cancel();
                    ctx.emit(Action::Custom("color_picker_dialog.cancel".to_string()));
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Enter | Key::KeypadEnter => {
                    let c = self.confirm();
                    ctx.emit(Action::Submitted(color_to_hex(c)));
                    ctx.redraw();
                    ctx.consume();
                }
                _ => {}
            }
        }
    }

    fn focusable(&self) -> bool {
        self.open
    }

    /// Tab steps through the picker, its hex field, OK and Cancel, and stays inside the dialog.
    fn wants_tab(&self) -> bool {
        self.open
    }

    fn accepts_text(&self) -> bool {
        self.open && self.picker.accepts_text()
    }

    fn cursor(&self, _bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.open {
            return None;
        }
        if self.hovered_button.or(self.pressed_button).is_some() {
            return Some(Cursor::Pointer);
        }
        self.picker.cursor(self.last_picker.get(), point)
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !self.open {
            return;
        }
        if !ctx.focused && self.picker.hex_focused {
            self.picker.hex_focused = false;
            ctx.redraw();
        }
        if ctx.focused && self.picker.enabled {
            let card = self.card_rect(&ctx.font, ctx.bounds);
            let picker_r = self.picker_rect(&ctx.font, card);
            if let Some(area) = self.picker.ime_area(picker_r, &ctx.font) {
                ctx.set_ime_area(area);
            }
        }
    }
}

/// What a [`FileChooser`] is picking.
///
/// Mirrors C# `UIBrowse`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileBrowseMode {
    #[default]
    Open,
    Save,
    Folder,
}

/// Kind of entry in a [`FileSystem`] directory listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileEntryKind {
    Directory,
    File,
}

/// A directory or file entry returned by [`FileSystem::list_dir`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub kind: FileEntryKind,
    pub size: u64,
    pub modified: Option<String>,
    pub hidden: bool,
}

/// Quick-access location in the left sidebar of [`FileChooser`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePlace {
    pub label: String,
    pub path: String,
    pub icon: String,
}

/// Filename extension/pattern filter (e.g., `"Pictures"`, `"*.png;*.jpg"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    pub patterns: Vec<String>,
}

impl FileFilter {
    pub const ALL_FILES: &'static str = "All files";

    pub fn all() -> Self {
        Self {
            name: Self::ALL_FILES.to_string(),
            patterns: vec!["*".to_string()],
        }
    }

    pub fn new(name: impl Into<String>, pattern_list: &str) -> Self {
        let patterns = pattern_list
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        Self {
            name: name.into(),
            patterns: if patterns.is_empty() {
                vec!["*".to_string()]
            } else {
                patterns
            },
        }
    }

    pub fn matches(&self, file_name: &str) -> bool {
        let lower_name = file_name.to_ascii_lowercase();
        for pattern in &self.patterns {
            if pattern == "*" || pattern == "*.*" {
                return true;
            }
            if let Some(ext) = pattern.strip_prefix("*.") {
                let suffix = format!(".{}", ext.to_ascii_lowercase());
                if lower_name.ends_with(&suffix) {
                    return true;
                }
            } else if lower_name == pattern.to_ascii_lowercase() {
                return true;
            }
        }
        false
    }

    pub fn default_extension(&self) -> Option<&str> {
        self.patterns.iter().find_map(|p| {
            let ext = p.strip_prefix("*.")?;
            (p != "*.*" && !ext.is_empty() && !ext.contains('*')).then_some(ext)
        })
    }
}

/// Result produced when a [`FileChooser`] finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileOutcome {
    Picked(String),
    Cancelled,
}

/// Portable file listing and directory creation interface for [`FileChooser`].
///
/// Decouples UI navigation/filtering/tests/Wasm from platform filesystem calls.
pub trait FileSystem: std::any::Any {
    fn list_dir(&self, path: &str) -> Result<Vec<FileEntry>, String>;
    fn exists(&self, path: &str) -> bool;
    fn is_dir(&self, path: &str) -> bool;
    fn is_file(&self, path: &str) -> bool;
    fn parent(&self, path: &str) -> Option<String>;
    fn join(&self, base: &str, name: &str) -> String;
    fn create_dir(&mut self, path: &str) -> Result<(), String>;
    fn places(&self) -> Vec<FilePlace> {
        Vec::new()
    }
    fn home_dir(&self) -> String {
        "/".to_string()
    }
    fn canonicalize(&self, path: &str) -> String {
        normalize_portable_path(path)
    }
    fn same_path(&self, a: &str, b: &str) -> bool {
        self.canonicalize(a) == self.canonicalize(b)
    }
}

pub fn normalize_portable_path(path: &str) -> String {
    let replaced = path.trim().replace('\\', "/");
    if replaced.is_empty() {
        return "/".to_string();
    }
    let has_drive = replaced.len() >= 2
        && replaced.as_bytes()[0].is_ascii_alphabetic()
        && replaced.as_bytes()[1] == b':';
    let mut prefix = String::new();
    let rest = if has_drive {
        prefix.push_str(&replaced[..2]);
        if replaced.len() > 2 && replaced.as_bytes()[2] == b'/' {
            prefix.push('/');
            &replaced[3..]
        } else {
            &replaced[2..]
        }
    } else if let Some(s) = replaced.strip_prefix('/') {
        prefix.push('/');
        s
    } else {
        replaced.as_str()
    };

    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() && parts.last() != Some(&"..") {
                    parts.pop();
                } else if prefix.is_empty() {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        if prefix.is_empty() {
            ".".to_string()
        } else {
            prefix
        }
    } else if prefix.is_empty() || prefix.ends_with('/') {
        format!("{prefix}{}", parts.join("/"))
    } else {
        format!("{prefix}/{}", parts.join("/"))
    }
}

/// Portable in-memory implementation of [`FileSystem`] for headless tests and Wasm.
#[derive(Clone, Debug)]
pub struct MemoryFileSystem {
    dirs: BTreeSet<String>,
    files: BTreeMap<String, (u64, Option<String>)>,
    places: Vec<FilePlace>,
    home: String,
}

impl Default for MemoryFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryFileSystem {
    pub fn new() -> Self {
        let mut dirs = BTreeSet::new();
        dirs.insert("/".to_string());
        Self {
            dirs,
            files: BTreeMap::new(),
            places: Vec::new(),
            home: "/".to_string(),
        }
    }

    pub fn set_home(&mut self, home: &str) {
        let norm = normalize_portable_path(home);
        self.add_dir(&norm);
        self.home = norm;
    }

    pub fn add_dir(&mut self, path: &str) {
        let norm = normalize_portable_path(path);
        let mut cur = String::new();
        for (idx, part) in norm.split('/').enumerate() {
            if idx == 0 && part.is_empty() {
                cur.push('/');
                self.dirs.insert(cur.clone());
                continue;
            }
            if part.is_empty() {
                continue;
            }
            if !cur.ends_with('/') && !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(part);
            self.dirs.insert(cur.clone());
        }
    }

    pub fn add_file(&mut self, path: &str, size: u64, modified: Option<&str>) {
        let norm = normalize_portable_path(path);
        if let Some(parent) = portable_parent(&norm) {
            self.add_dir(&parent);
        }
        self.files
            .insert(norm, (size, modified.map(str::to_string)));
    }

    pub fn add_place(
        &mut self,
        label: impl Into<String>,
        path: impl Into<String>,
        icon: impl Into<String>,
    ) {
        let p = normalize_portable_path(&path.into());
        self.add_dir(&p);
        self.places.push(FilePlace {
            label: label.into(),
            path: p,
            icon: icon.into(),
        });
    }
}

fn portable_parent(norm: &str) -> Option<String> {
    if norm == "/" || norm.is_empty() {
        return None;
    }
    let trimmed = norm.trim_end_matches('/');
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".to_string()),
        Some(idx) => {
            let head = &trimmed[..idx];
            if head.len() == 2 && head.as_bytes()[1] == b':' {
                Some(format!("{head}/"))
            } else {
                Some(head.to_string())
            }
        }
        None => None,
    }
}

impl FileSystem for MemoryFileSystem {
    fn list_dir(&self, path: &str) -> Result<Vec<FileEntry>, String> {
        let dir = normalize_portable_path(path);
        if !self.dirs.contains(&dir) {
            return Err(format!("{dir} does not exist"));
        }
        let mut out = Vec::new();
        for d in &self.dirs {
            if d == &dir {
                continue;
            }
            if portable_parent(d).as_deref() == Some(dir.as_str()) {
                let name = d.rsplit('/').next().unwrap_or(d).to_string();
                out.push(FileEntry {
                    hidden: name.starts_with('.'),
                    name,
                    path: d.clone(),
                    kind: FileEntryKind::Directory,
                    size: 0,
                    modified: None,
                });
            }
        }
        for (f, (size, modified)) in &self.files {
            if portable_parent(f).as_deref() == Some(dir.as_str()) {
                let name = f.rsplit('/').next().unwrap_or(f).to_string();
                out.push(FileEntry {
                    hidden: name.starts_with('.'),
                    name,
                    path: f.clone(),
                    kind: FileEntryKind::File,
                    size: *size,
                    modified: modified.clone(),
                });
            }
        }
        Ok(out)
    }

    fn exists(&self, path: &str) -> bool {
        let p = normalize_portable_path(path);
        self.dirs.contains(&p) || self.files.contains_key(&p)
    }

    fn is_dir(&self, path: &str) -> bool {
        self.dirs.contains(&normalize_portable_path(path))
    }

    fn is_file(&self, path: &str) -> bool {
        self.files.contains_key(&normalize_portable_path(path))
    }

    fn parent(&self, path: &str) -> Option<String> {
        portable_parent(&normalize_portable_path(path))
    }

    fn join(&self, base: &str, name: &str) -> String {
        let name_norm = name.replace('\\', "/");
        if name_norm.starts_with('/')
            || (name_norm.len() >= 2
                && name_norm.as_bytes()[0].is_ascii_alphabetic()
                && name_norm.as_bytes()[1] == b':')
        {
            return normalize_portable_path(&name_norm);
        }
        let b = normalize_portable_path(base);
        if b.ends_with('/') {
            normalize_portable_path(&format!("{b}{name_norm}"))
        } else {
            normalize_portable_path(&format!("{b}/{name_norm}"))
        }
    }

    fn create_dir(&mut self, path: &str) -> Result<(), String> {
        let norm = normalize_portable_path(path);
        if self.exists(&norm) {
            return Err(format!("{norm} already exists"));
        }
        self.add_dir(&norm);
        Ok(())
    }

    fn places(&self) -> Vec<FilePlace> {
        if !self.places.is_empty() {
            return self.places.clone();
        }
        vec![FilePlace {
            label: "Home".to_string(),
            path: self.home.clone(),
            icon: "home".to_string(),
        }]
    }

    fn home_dir(&self) -> String {
        self.home.clone()
    }
}

/// Optional native filesystem implementation using `std::fs` (non-Wasm targets).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Default)]
pub struct NativeFileSystem {
    pub roots: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeFileSystem {
    pub fn new() -> Self {
        Self { roots: Vec::new() }
    }

    pub fn with_roots(roots: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            roots: roots.into_iter().map(Into::into).collect(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl FileSystem for NativeFileSystem {
    fn list_dir(&self, path: &str) -> Result<Vec<FileEntry>, String> {
        let read = std::fs::read_dir(path).map_err(|e| e.to_string())?;
        let mut entries = Vec::new();
        for item in read {
            let Ok(entry) = item else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let entry_path = entry.path().to_string_lossy().into_owned();
            let meta = entry.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            let size = meta
                .as_ref()
                .map_or(0, |m| if is_dir { 0 } else { m.len() });
            entries.push(FileEntry {
                hidden: name.starts_with('.'),
                name,
                path: entry_path,
                kind: if is_dir {
                    FileEntryKind::Directory
                } else {
                    FileEntryKind::File
                },
                size,
                modified: None,
            });
        }
        Ok(entries)
    }

    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }

    fn is_dir(&self, path: &str) -> bool {
        std::path::Path::new(path).is_dir()
    }

    fn is_file(&self, path: &str) -> bool {
        std::path::Path::new(path).is_file()
    }

    fn parent(&self, path: &str) -> Option<String> {
        std::path::Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn join(&self, base: &str, name: &str) -> String {
        let joined = std::path::Path::new(base).join(name);
        joined.to_string_lossy().into_owned()
    }

    fn create_dir(&mut self, path: &str) -> Result<(), String> {
        std::fs::create_dir(path).map_err(|e| e.to_string())
    }

    fn places(&self) -> Vec<FilePlace> {
        let mut out = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut push_unique = |label: String, path: String, icon: &str| {
            let p = std::path::Path::new(&path);
            if !p.is_dir() {
                return;
            }
            let canon = self.canonicalize(&path);
            if seen.iter().any(|s| self.same_path(s, &canon)) {
                return;
            }
            seen.push(canon.clone());
            out.push(FilePlace {
                label,
                path: canon,
                icon: icon.to_string(),
            });
        };

        let home = self.home_dir();
        push_unique("Home".to_string(), home.clone(), "home");
        for root in &self.roots {
            let label = std::path::Path::new(root)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| root.clone());
            push_unique(label, root.clone(), "root");
        }
        for (label, sub, icon) in [
            ("Desktop", "Desktop", "desktop"),
            ("Documents", "Documents", "docs"),
            ("Downloads", "Downloads", "downloads"),
            ("Pictures", "Pictures", "media"),
        ] {
            let candidate = self.join(&home, sub);
            push_unique(label.to_string(), candidate, icon);
        }
        #[cfg(windows)]
        {
            for letter in b'A'..=b'Z' {
                let drive = format!("{}:\\", letter as char);
                if std::path::Path::new(&drive).exists() {
                    push_unique(format!("{}:", letter as char), drive, "drive");
                }
            }
        }
        #[cfg(not(windows))]
        {
            push_unique("/".to_string(), "/".to_string(), "drive");
        }
        out
    }

    fn home_dir(&self) -> String {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty() && std::path::Path::new(s).is_dir())
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "/".to_string())
            })
    }

    fn canonicalize(&self, path: &str) -> String {
        let p = std::path::Path::new(path);
        if let Ok(abs) = std::fs::canonicalize(p) {
            let s = abs.to_string_lossy().into_owned();
            // Strip Windows verbatim prefix for cleaner display.
            return s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
        }
        normalize_portable_path(path)
    }

    fn same_path(&self, a: &str, b: &str) -> bool {
        #[cfg(windows)]
        {
            self.canonicalize(a)
                .eq_ignore_ascii_case(&self.canonicalize(b))
        }
        #[cfg(not(windows))]
        {
            self.canonicalize(a) == self.canonicalize(b)
        }
    }
}

/// File classification and formatting helpers ported from C# `UIFileKinds`.
pub struct FileKinds;

impl FileKinds {
    pub fn format_size(bytes: u64) -> String {
        if bytes < 1000 {
            format!("{bytes} bytes")
        } else if bytes < 1_000_000 {
            let kb = ((bytes as f64) / 1000.0).round().max(1.0) as u64;
            format!("{kb} KB")
        } else if bytes < 1_000_000_000 {
            let mb = (bytes as f64) / 1_000_000.0;
            format!("{mb:.1} MB").replace(".0 MB", " MB")
        } else {
            let gb = (bytes as f64) / 1_000_000_000.0;
            format!("{gb:.1} GB").replace(".0 GB", " GB")
        }
    }

    pub fn is_text(path: &str) -> bool {
        let ext = path
            .rsplit('.')
            .next()
            .filter(|_| path.contains('.'))
            .map(str::to_ascii_lowercase);
        let Some(ext) = ext else {
            return true;
        };
        if ext == "svg" {
            return true;
        }
        !matches!(
            ext.as_str(),
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "bmp"
                | "webp"
                | "ico"
                | "aseprite"
                | "ase"
                | "avif"
                | "heic"
                | "ttf"
                | "otf"
                | "fnt"
                | "woff"
                | "woff2"
                | "wav"
                | "ogg"
                | "mp3"
                | "flac"
                | "mp4"
                | "mov"
                | "avi"
                | "mkv"
                | "zip"
                | "7z"
                | "gz"
                | "tar"
                | "rar"
                | "xz"
                | "bz2"
                | "pdf"
                | "exe"
                | "dll"
                | "pdb"
                | "so"
                | "dylib"
                | "bin"
                | "o"
                | "obj"
                | "lib"
                | "a"
                | "class"
                | "jar"
                | "sqlite"
                | "db"
        )
    }

}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DisplayRow {
    label: String,
    is_up: bool,
    kind: FileEntryKind,
    path: String,
    size_text: String,
    modified_text: String,
}

/// A finger or pen on the list of entries, which scrolls it once it has moved far enough.
#[derive(Clone, Copy, Debug)]
struct ChooserTouch {
    id: u64,
    start_y: f32,
    last_y: f32,
    last_time: f64,
    /// How fast the list follows the finger, pixels a second (down the list positive).
    velocity: f32,
    dragging: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChooserFocus {
    Name,
    Path,
    Entries,
    Places,
}

#[derive(Clone, Debug)]
struct Crumb {
    label: String,
    path: String,
}

#[derive(Clone, Copy, Debug)]
struct ChooserLayout {
    card: Rect,
    back_btn: Rect,
    forward_btn: Rect,
    up_btn: Rect,
    path_bar: Rect,
    places_rect: Rect,
    entries_rect: Rect,
    entries_header: Rect,
    entries_body: Rect,
    name_box: Rect,
    filter_btn: Option<Rect>,
    hidden_btn: Rect,
    message_rect: Rect,
    new_folder_btn: Rect,
    cancel_btn: Rect,
    accept_btn: Rect,
}

/// Portable file/folder chooser dialog widget backed by a [`FileSystem`] provider.
///
/// Mirrors C# `UIFileBrowser` and `UIFileDialogs`.
pub struct FileChooser {
    fs: Box<dyn FileSystem>,
    mode: FileBrowseMode,
    title: String,
    folder: String,
    filters: Vec<FileFilter>,
    filter_index: usize,
    show_hidden: bool,
    places: Vec<FilePlace>,
    crumbs: Vec<Crumb>,
    rows: Vec<DisplayRow>,
    empty_note: String,
    selected_row: Option<usize>,
    scroll_y: f32,
    backward: Vec<String>,
    forward: Vec<String>,
    path_input: LineInput,
    name_input: LineInput,
    editing_path: bool,
    naming_folder: bool,
    name_before_folder: String,
    name_from_row: bool,
    keyed: bool,
    confirming_overwrite: Option<String>,
    message: String,
    focus: ChooserFocus,
    open: bool,
    modal: bool,
    outcome: Option<FileOutcome>,
    last_click: Option<(usize, f64)>,
    scroll_ease: ScrollEase,
    touch: Option<ChooserTouch>,
    last_wheel: f64,
}

impl FileChooser {
    const CARD_W: f32 = 820.0;
    const CARD_H: f32 = 560.0;
    const PAD: f32 = space::EDGE;
    const GAP: f32 = space::INNER;
    const NAV_BTN: f32 = height::BUTTON;
    const ROW_H: f32 = 28.0;
    const HEADER_H: f32 = 28.0;
    const PLACES_W: f32 = 185.0;

    pub fn with_fs(
        mode: FileBrowseMode,
        title: impl Into<String>,
        directory: &str,
        initial_name: impl Into<String>,
        filters: Vec<FileFilter>,
        fs: Box<dyn FileSystem>,
    ) -> Self {
        let mut all_filters = vec![FileFilter::all()];
        all_filters.extend(filters);
        let start_dir = if fs.is_dir(directory) {
            fs.canonicalize(directory)
        } else {
            fs.home_dir()
        };
        let initial_name = initial_name.into();
        let mut chooser = Self {
            places: fs.places(),
            fs,
            mode,
            title: title.into(),
            folder: start_dir.clone(),
            filters: all_filters,
            filter_index: 0,
            show_hidden: false,
            crumbs: Vec::new(),
            rows: Vec::new(),
            empty_note: String::new(),
            selected_row: None,
            scroll_y: 0.0,
            backward: Vec::new(),
            forward: Vec::new(),
            path_input: LineInput::new(&start_dir),
            name_input: LineInput::new(&initial_name),
            editing_path: false,
            naming_folder: false,
            name_before_folder: String::new(),
            name_from_row: false,
            keyed: false,
            confirming_overwrite: None,
            message: String::new(),
            focus: ChooserFocus::Name,
            open: true,
            modal: true,
            outcome: None,
            last_click: None,
            scroll_ease: ScrollEase::new(),
            touch: None,
            last_wheel: 0.0,
        };
        chooser.name_input.placeholder = chooser.name_placeholder().to_string();
        if mode == FileBrowseMode::Save && !initial_name.is_empty() {
            if let Some(dot) = initial_name.rfind('.') {
                if dot > 0 {
                    chooser.name_input.select_range(0, dot);
                } else {
                    chooser.name_input.select_all();
                }
            } else {
                chooser.name_input.select_all();
            }
        } else if !initial_name.is_empty() {
            chooser.name_input.select_all();
        }
        chooser.refresh_dir(&start_dir);
        if mode == FileBrowseMode::Open && !initial_name.is_empty() {
            if let Some(idx) = chooser
                .rows
                .iter()
                .position(|r| !r.is_up && r.label == initial_name)
            {
                chooser.selected_row = Some(idx);
                chooser.keyed = true;
            }
        }
        chooser
    }

    pub fn in_memory(
        mode: FileBrowseMode,
        title: impl Into<String>,
        directory: &str,
        initial_name: impl Into<String>,
        filters: Vec<FileFilter>,
        fs: MemoryFileSystem,
    ) -> Self {
        Self::with_fs(mode, title, directory, initial_name, filters, Box::new(fs))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn native(
        mode: FileBrowseMode,
        title: impl Into<String>,
        directory: &str,
        initial_name: impl Into<String>,
        filters: Vec<FileFilter>,
        roots: Vec<String>,
    ) -> Self {
        Self::with_fs(
            mode,
            title,
            directory,
            initial_name,
            filters,
            Box::new(NativeFileSystem::with_roots(roots)),
        )
    }

    pub fn with_modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    pub fn mode(&self) -> FileBrowseMode {
        self.mode
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    pub fn modal(&self) -> bool {
        self.modal
    }

    pub fn set_modal(&mut self, modal: bool) {
        self.modal = modal;
    }

    pub fn fs(&self) -> &dyn FileSystem {
        self.fs.as_ref()
    }

    pub fn fs_mut(&mut self) -> &mut dyn FileSystem {
        self.fs.as_mut()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn reopen(&mut self) {
        self.open = true;
        self.outcome = None;
        self.confirming_overwrite = None;
        self.last_click = None;
        let dir = self.folder.clone();
        self.refresh_dir(&dir);
    }

    pub fn reopen_in(&mut self, directory: &str) {
        self.open = true;
        self.outcome = None;
        self.confirming_overwrite = None;
        self.last_click = None;
        if !directory.is_empty() && self.fs.is_dir(directory) {
            self.refresh_dir(directory);
        } else {
            let dir = self.folder.clone();
            self.refresh_dir(&dir);
        }
    }

    pub fn outcome(&self) -> Option<&FileOutcome> {
        self.outcome.as_ref()
    }

    /// Takes the outcome the chooser has come to, leaving none, for the wrapper that answers it once. The chooser
    /// stays shut until it is reopened, which clears any outcome as well.
    pub fn take_outcome(&mut self) -> Option<FileOutcome> {
        self.outcome.take()
    }

    /// The index in [`entries`](Self::entries) of the row that is under `point` when the chooser is painted in
    /// `bounds`, none for a point off the list, on its header, past its last row or on a row that is scrolled out of
    /// it. It is what a press there picks: the list scrolled as far as it is now, with what it is stretched past its
    /// ends under a finger.
    pub fn entry_at_point(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        if !self.open {
            return None;
        }
        let body = self.layout(bounds).entries_body;
        if !body.contains(point) {
            return None;
        }
        let y = point.y - body.y + self.shown_scroll(body.height) + self.scroll_ease.over.stretch;
        if !y.is_finite() || y < 0.0 {
            return None;
        }
        let row = (y / Self::ROW_H) as usize;
        (row < self.rows.len()).then_some(row)
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    pub fn refresh(&mut self) {
        let dir = self.folder.clone();
        self.refresh_dir(&dir);
    }

    pub fn name(&self) -> &str {
        &self.name_input.text
    }

    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name_input.set_text(name);
        self.seek_from_name();
    }

    pub fn path_text(&self) -> &str {
        &self.path_input.text
    }

    pub fn set_path_text(&mut self, path: impl Into<String>) {
        self.path_input.set_text(path);
    }

    pub fn begin_edit_path(&mut self) {
        self.editing_path = true;
        self.path_input.set_text(&self.folder);
        self.path_input.select_all();
        self.focus = ChooserFocus::Path;
    }

    pub fn cancel_edit_path(&mut self) {
        self.editing_path = false;
        self.path_input.set_text(&self.folder);
        self.focus = ChooserFocus::Name;
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = message.into();
    }

    pub fn confirming_overwrite(&self) -> Option<&str> {
        self.confirming_overwrite.as_deref()
    }

    pub fn empty_note(&self) -> &str {
        &self.empty_note
    }

    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    pub fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        let dir = self.folder.clone();
        self.refresh_dir(&dir);
    }

    pub fn filters(&self) -> &[FileFilter] {
        &self.filters
    }

    pub fn set_filters(&mut self, filters: Vec<FileFilter>) {
        let mut all = vec![FileFilter::all()];
        all.extend(filters);
        self.filters = all;
        self.filter_index = self.filter_index.min(self.filters.len().saturating_sub(1));
        self.refresh();
    }

    pub fn filter_index(&self) -> usize {
        self.filter_index
    }

    pub fn filter_name(&self) -> &str {
        self.filters
            .get(self.filter_index)
            .map(|f| f.name.as_str())
            .unwrap_or(FileFilter::ALL_FILES)
    }

    pub fn set_filter_index(&mut self, index: usize) {
        if index < self.filters.len() {
            self.filter_index = index;
            let dir = self.folder.clone();
            self.refresh_dir(&dir);
        }
    }

    pub fn set_filter_name(&mut self, name: &str) -> bool {
        if let Some(pos) = self.filters.iter().position(|f| f.name == name) {
            self.set_filter_index(pos);
            true
        } else {
            false
        }
    }

    pub fn entries(&self) -> Vec<&str> {
        self.rows.iter().map(|r| r.label.as_str()).collect()
    }

    pub fn entry_path(&self, index: usize) -> Option<&str> {
        self.rows.get(index).map(|r| r.path.as_str())
    }

    pub fn entry_details(&self, index: usize) -> Option<(FileEntryKind, &str, &str, &str)> {
        self.rows.get(index).map(|r| {
            (
                r.kind,
                r.path.as_str(),
                r.size_text.as_str(),
                r.modified_text.as_str(),
            )
        })
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected_row
    }

    pub fn set_selected_index(&mut self, index: Option<usize>) {
        match index {
            Some(i) if i < self.rows.len() => self.choose_index(i),
            _ => self.selected_row = None,
        }
    }

    pub fn selected_entry(&self) -> Option<&str> {
        self.selected_row
            .and_then(|i| self.rows.get(i))
            .map(|r| r.label.as_str())
    }

    pub fn choose_entry(&mut self, label: &str) -> bool {
        if let Some(idx) = self.rows.iter().position(|r| r.label == label) {
            self.choose_index(idx);
            true
        } else {
            false
        }
    }

    pub fn activate_entry(&mut self, label: &str) -> Option<FileOutcome> {
        let idx = self.rows.iter().position(|r| r.label == label)?;
        self.activate_index(idx)
    }

    pub fn crumbs(&self) -> Vec<&str> {
        self.crumbs.iter().map(|c| c.label.as_str()).collect()
    }

    pub fn crumb_paths(&self) -> Vec<&str> {
        self.crumbs.iter().map(|c| c.path.as_str()).collect()
    }

    pub fn places(&self) -> &[FilePlace] {
        &self.places
    }

    pub fn refresh_places(&mut self) {
        self.places = self.fs.places();
    }

    pub fn select_place(&mut self, index: usize) -> bool {
        let Some(path) = self.places.get(index).map(|p| p.path.clone()) else {
            return false;
        };
        self.go_to(&path)
    }

    pub fn can_go_back(&self) -> bool {
        !self.backward.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn can_go_up(&self) -> bool {
        self.fs.parent(&self.folder).is_some()
    }

    pub fn backward_history(&self) -> &[String] {
        &self.backward
    }

    pub fn forward_history(&self) -> &[String] {
        &self.forward
    }

    pub fn restore_backward_history(&mut self, history: Vec<String>) {
        self.backward = history;
    }

    pub fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    pub fn set_scroll_y(&mut self, y: f32) {
        self.scroll_ease.stop();
        let max_scroll = (self.rows.len() as f32 * Self::ROW_H).max(0.0);
        self.scroll_y = y.clamp(0.0, max_scroll);
    }

    pub fn is_naming_folder(&self) -> bool {
        self.naming_folder
    }

    pub fn is_editing_path(&self) -> bool {
        self.editing_path
    }

    fn name_placeholder(&self) -> &'static str {
        match self.mode {
            FileBrowseMode::Save => "The file's name",
            FileBrowseMode::Folder => "A folder in here, or a path",
            FileBrowseMode::Open => "A name, or a path",
        }
    }

    fn accept_label(&self) -> &'static str {
        if self.naming_folder {
            "Create"
        } else {
            match self.mode {
                FileBrowseMode::Save => "Save",
                FileBrowseMode::Folder => "Choose",
                FileBrowseMode::Open => "Open",
            }
        }
    }

    fn selected_filter(&self) -> &FileFilter {
        self.filters
            .get(self.filter_index)
            .unwrap_or(&self.filters[0])
    }

    fn refresh_dir(&mut self, target: &str) {
        let listed = match self.fs.list_dir(target) {
            Ok(list) => list,
            Err(err) => {
                self.message = format!("{target} can't be read, {err}");
                return;
            }
        };
        let canon = self.fs.canonicalize(target);
        self.folder = canon.clone();
        self.path_input.set_text(&canon);
        self.editing_path = false;
        self.confirming_overwrite = None;
        self.message.clear();
        self.scroll_ease.stop();
        self.scroll_y = 0.0;
        self.selected_row = None;

        let mut dirs = Vec::new();
        let mut all_files = Vec::new();
        for item in listed {
            if !self.show_hidden && item.hidden {
                continue;
            }
            match item.kind {
                FileEntryKind::Directory => dirs.push(item),
                FileEntryKind::File if self.mode != FileBrowseMode::Folder => all_files.push(item),
                FileEntryKind::File => {}
            }
        }
        dirs.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        });
        all_files.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        });

        let filter = self.selected_filter();
        let total_files = all_files.len();
        let matched_files: Vec<FileEntry> = all_files
            .into_iter()
            .filter(|f| filter.matches(&f.name))
            .collect();
        let filtered_out = matched_files.len() < total_files;

        self.rows.clear();
        if let Some(parent) = self.fs.parent(&canon) {
            self.rows.push(DisplayRow {
                label: "..".to_string(),
                is_up: true,
                kind: FileEntryKind::Directory,
                path: parent,
                size_text: String::new(),
                modified_text: String::new(),
            });
        }
        let dir_count = dirs.len();
        for d in dirs {
            self.rows.push(DisplayRow {
                label: format!("{}/", d.name),
                is_up: false,
                kind: FileEntryKind::Directory,
                path: d.path,
                size_text: String::new(),
                modified_text: d.modified.unwrap_or_default(),
            });
        }
        let file_count = matched_files.len();
        for f in matched_files {
            self.rows.push(DisplayRow {
                label: f.name,
                is_up: false,
                kind: FileEntryKind::File,
                path: f.path,
                size_text: FileKinds::format_size(f.size),
                modified_text: f.modified.unwrap_or_default(),
            });
        }

        self.empty_note = if dir_count + file_count > 0 {
            String::new()
        } else if filtered_out {
            format!("No {} in here", self.filter_name())
        } else if self.mode == FileBrowseMode::Folder {
            "There are no folders in here".to_string()
        } else {
            "This folder is empty".to_string()
        };

        self.rebuild_crumbs();
    }

    fn rebuild_crumbs(&mut self) {
        let mut out = Vec::new();
        let mut cur = Some(self.folder.clone());
        while let Some(path) = cur {
            let parent = self.fs.parent(&path);
            let label = if parent.is_none() {
                let trimmed = path.trim_end_matches(['/', '\\']);
                if trimmed.is_empty() {
                    "/".to_string()
                } else {
                    trimmed.to_string()
                }
            } else {
                path.trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&path)
                    .to_string()
            };
            out.push(Crumb {
                label,
                path: path.clone(),
            });
            cur = parent.filter(|p| !self.fs.same_path(p, &path));
        }
        out.reverse();
        self.crumbs = out;
    }

    pub fn go_to(&mut self, target: &str) -> bool {
        let prev = self.folder.clone();
        self.refresh_dir(target);
        if self.fs.same_path(&prev, &self.folder) {
            return false;
        }
        self.backward.push(prev);
        self.forward.clear();
        true
    }

    pub fn go_up(&mut self) -> bool {
        let Some(parent) = self.fs.parent(&self.folder) else {
            return false;
        };
        let came_from = self.folder.clone();
        if self.go_to(&parent) {
            self.pick_child_folder(&came_from);
            true
        } else {
            false
        }
    }

    pub fn go_back(&mut self) -> bool {
        let Some(target) = self.backward.pop() else {
            return false;
        };
        let left = self.folder.clone();
        self.forward.push(left.clone());
        self.refresh_dir(&target);
        self.pick_child_folder(&left);
        true
    }

    pub fn go_forward(&mut self) -> bool {
        let Some(target) = self.forward.pop() else {
            return false;
        };
        let left = self.folder.clone();
        self.backward.push(left.clone());
        self.refresh_dir(&target);
        self.pick_child_folder(&left);
        true
    }

    fn pick_child_folder(&mut self, child_path: &str) {
        let leaf = child_path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("");
        if leaf.is_empty() {
            return;
        }
        let wanted = format!("{leaf}/");
        if let Some(idx) = self.rows.iter().position(|r| r.label == wanted) {
            self.selected_row = Some(idx);
            self.keyed = true;
        }
    }

    pub fn press_crumb(&mut self, index: usize) -> bool {
        if let Some(c) = self.crumbs.get(index).map(|c| c.path.clone()) {
            self.go_to(&c)
        } else {
            false
        }
    }

    pub fn choose_index(&mut self, index: usize) {
        if index >= self.rows.len() {
            return;
        }
        self.selected_row = Some(index);
        self.confirming_overwrite = None;
        self.message.clear();
        if self.mode == FileBrowseMode::Folder {
            return;
        }
        let row = &self.rows[index];
        if row.kind == FileEntryKind::File {
            self.name_input.set_text(&row.label);
            self.name_input.select_all();
            self.name_from_row = true;
        } else if self.name_from_row {
            self.name_input.set_text("");
            self.name_from_row = false;
        }
    }

    pub fn activate_index(&mut self, index: usize) -> Option<FileOutcome> {
        let row = self.rows.get(index)?.clone();
        if row.is_up {
            self.go_up();
            return None;
        }
        if row.kind == FileEntryKind::Directory {
            self.go_to(&row.path);
            return None;
        }
        if self.mode != FileBrowseMode::Folder {
            self.name_input.set_text(&row.label);
        }
        self.accept()
    }

    pub fn type_path(&mut self, typed: &str) -> Option<FileOutcome> {
        let mut at = typed.trim().trim_matches('"').to_string();
        if at == "~" {
            at = self.fs.home_dir();
        } else if let Some(rest) = at.strip_prefix("~/").or_else(|| at.strip_prefix("~\\")) {
            let home = self.fs.home_dir();
            at = self.fs.join(&home, rest);
        } else if !is_rooted_path(&at) {
            at = self.fs.join(&self.folder, &at);
        }

        if self.mode == FileBrowseMode::Folder && self.fs.same_path(&at, &self.folder) {
            return self.accept();
        }

        if self.fs.is_dir(&at) {
            self.go_to(&at);
            self.focus = ChooserFocus::Name;
            return None;
        }

        let takes = match self.mode {
            FileBrowseMode::Open => self.fs.is_file(&at),
            FileBrowseMode::Save => self.fs.parent(&at).is_some_and(|p| self.fs.is_dir(&p)),
            FileBrowseMode::Folder => false,
        };
        if !takes {
            self.message = format!("there's nothing at {at}");
            self.path_input.set_text(&self.folder);
            return None;
        }
        if let Some(parent) = self.fs.parent(&at) {
            self.go_to(&parent);
        }
        let leaf = at.rsplit(['/', '\\']).next().unwrap_or(&at).to_string();
        self.name_input.set_text(leaf);
        self.accept()
    }

    pub fn begin_new_folder(&mut self) {
        if self.naming_folder {
            return;
        }
        self.naming_folder = true;
        self.name_before_folder = self.name_input.text.clone();
        self.name_input.set_text("");
        self.name_input.placeholder = "The new folder's name, Enter makes it".to_string();
        self.focus = ChooserFocus::Name;
        self.message = "name the folder".to_string();
    }

    pub fn stop_naming(&mut self) {
        if !self.naming_folder {
            return;
        }
        self.naming_folder = false;
        let prev = std::mem::take(&mut self.name_before_folder);
        self.name_input.set_text(prev);
        self.name_input.placeholder = self.name_placeholder().to_string();
        self.message.clear();
    }

    pub fn make_new_folder(&mut self, folder_name: &str) -> bool {
        let trimmed = folder_name.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == ".."
            || trimmed.contains(['/', '\\', '\0'])
        {
            self.message = "that can't be a folder's name".to_string();
            return false;
        }
        let target = self.fs.join(&self.folder, trimmed);
        if self.fs.exists(&target) {
            self.message = format!("there's a {trimmed} here already");
            return false;
        }
        if let Err(err) = self.fs.create_dir(&target) {
            self.message = format!("no folder could be made here, {err}");
            return false;
        }
        self.stop_naming();
        self.go_to(&target);
        true
    }

    pub fn accept(&mut self) -> Option<FileOutcome> {
        if !self.open {
            return None;
        }
        if self.naming_folder {
            let folder_name = self.name_input.text.clone();
            self.make_new_folder(&folder_name);
            return None;
        }
        if self.mode == FileBrowseMode::Folder {
            return self.accept_folder();
        }
        let typed = self.name_input.text.trim().to_string();
        if typed.is_empty() {
            self.message = if self.mode == FileBrowseMode::Save {
                "it needs a name".to_string()
            } else {
                "pick a file".to_string()
            };
            return None;
        }

        let candidate = if is_rooted_path(&typed) {
            self.fs.canonicalize(&typed)
        } else {
            self.fs.canonicalize(&self.fs.join(&self.folder, &typed))
        };

        if self.fs.is_dir(&candidate) {
            self.go_to(&candidate);
            self.name_input.set_text("");
            return None;
        }

        if self.mode == FileBrowseMode::Open {
            if !self.fs.is_file(&candidate) {
                if let Some(idx) = self.sought_row_index(&typed) {
                    if self.rows[idx].kind == FileEntryKind::Directory {
                        self.name_input.set_text("");
                    }
                    return self.activate_index(idx);
                }
                self.message = format!("there's no {typed} here");
                return None;
            }
            return Some(self.finish_picked(candidate));
        }

        // Save mode: append filter default extension when none is present.
        let mut save_path = candidate;
        let leaf = save_path.rsplit(['/', '\\']).next().unwrap_or(&save_path);
        if !leaf.contains('.') {
            if let Some(ext) = self.selected_filter().default_extension() {
                save_path = format!("{save_path}.{ext}");
            }
        }
        if let Some(parent) = self.fs.parent(&save_path) {
            if !self.fs.is_dir(&parent) {
                self.message = format!("there's no folder {parent}");
                return None;
            }
        }
        if self.fs.is_file(&save_path)
            && !self
                .confirming_overwrite
                .as_deref()
                .is_some_and(|c| self.fs.same_path(c, &save_path))
        {
            let name = save_path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&save_path)
                .to_string();
            self.confirming_overwrite = Some(save_path);
            self.message = format!("{name} is there already, Save again to replace it");
            return None;
        }

        Some(self.finish_picked(save_path))
    }

    fn accept_folder(&mut self) -> Option<FileOutcome> {
        let typed = self.name_input.text.trim().to_string();
        if typed.is_empty() {
            let chosen = self
                .selected_row
                .and_then(|i| self.rows.get(i))
                .filter(|r| !r.is_up && r.kind == FileEntryKind::Directory)
                .map(|r| r.path.clone())
                .unwrap_or_else(|| self.folder.clone());
            return Some(self.finish_picked(chosen));
        }
        let candidate = if is_rooted_path(&typed) {
            self.fs.canonicalize(&typed)
        } else {
            self.fs.canonicalize(&self.fs.join(&self.folder, &typed))
        };
        if self.fs.is_dir(&candidate) {
            self.go_to(&candidate);
            self.name_input.set_text("");
            return None;
        }
        if let Some(idx) = self.sought_row_index(&typed) {
            if self.rows[idx].kind == FileEntryKind::Directory {
                let path = self.rows[idx].path.clone();
                self.go_to(&path);
                self.name_input.set_text("");
                return None;
            }
        }
        self.message = format!("there's no folder {typed} here");
        None
    }

    fn finish_picked(&mut self, path: String) -> FileOutcome {
        let outcome = FileOutcome::Picked(path);
        self.outcome = Some(outcome.clone());
        self.open = false;
        outcome
    }

    pub fn cancel(&mut self) -> FileOutcome {
        let outcome = FileOutcome::Cancelled;
        self.outcome = Some(outcome.clone());
        self.open = false;
        outcome
    }

    fn seek_from_name(&mut self) {
        self.keyed = false;
        self.name_from_row = false;
        if self.mode == FileBrowseMode::Save || self.naming_folder {
            return;
        }
        let typed = self.name_input.text.trim();
        if typed.is_empty() || typed.contains(['/', '\\']) {
            self.selected_row = None;
            return;
        }
        self.selected_row = self.sought_row_index(typed);
    }

    fn sought_row_index(&self, typed: &str) -> Option<usize> {
        let q = typed.to_ascii_lowercase();
        if q.is_empty() {
            return None;
        }
        self.rows.iter().position(|r| {
            !r.is_up
                && r.label
                    .trim_end_matches('/')
                    .to_ascii_lowercase()
                    .starts_with(&q)
        })
    }

    fn step_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let next = match self.selected_row {
            None => {
                if delta >= 0 {
                    0
                } else {
                    self.rows.len() - 1
                }
            }
            Some(cur) => (cur as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize,
        };
        self.selected_row = Some(next);
        self.keyed = true;
    }

    fn layout(&self, viewport: Rect) -> ChooserLayout {
        let w = Self::CARD_W.min((viewport.width - 24.0).max(480.0));
        let h = Self::CARD_H.min((viewport.height - 24.0).max(360.0));
        let card = Rect::new(
            viewport.x + (viewport.width - w) * 0.5,
            viewport.y + (viewport.height - h) * 0.5,
            w,
            h,
        );
        let title_h = 26.0;
        let inner_w = w - Self::PAD * 2.0;
        let x0 = card.x + Self::PAD;
        let mut y = card.y + Self::PAD + title_h + 6.0;

        let back_btn = Rect::new(x0, y, Self::NAV_BTN, Self::NAV_BTN);
        let forward_btn = Rect::new(
            back_btn.right() + Self::GAP,
            y,
            Self::NAV_BTN,
            Self::NAV_BTN,
        );
        let up_btn = Rect::new(
            forward_btn.right() + Self::GAP,
            y,
            Self::NAV_BTN,
            Self::NAV_BTN,
        );
        let path_x = up_btn.right() + Self::GAP;
        let path_bar = Rect::new(
            path_x,
            y,
            (card.right() - Self::PAD - path_x).max(80.0),
            Self::NAV_BTN,
        );
        y += Self::NAV_BTN + Self::GAP;

        let bottom_rows_h = 30.0 * 3.0 + Self::GAP * 3.0;
        let list_h = (card.bottom() - Self::PAD - bottom_rows_h - y).max(120.0);
        let places_rect = Rect::new(x0, y, Self::PLACES_W, list_h);
        let entries_x = places_rect.right() + Self::GAP;
        let entries_rect = Rect::new(
            entries_x,
            y,
            (card.right() - Self::PAD - entries_x).max(180.0),
            list_h,
        );
        let entries_header = Rect::new(
            entries_rect.x,
            entries_rect.y,
            entries_rect.width,
            Self::HEADER_H,
        );
        let entries_body = Rect::new(
            entries_rect.x,
            entries_header.bottom(),
            entries_rect.width,
            (entries_rect.height - Self::HEADER_H).max(1.0),
        );
        y += list_h + Self::GAP;

        let name_box = Rect::new(x0, y, inner_w, 30.0);
        y += 30.0 + Self::GAP;

        let mut opt_x = x0;
        let filter_btn = if self.mode != FileBrowseMode::Folder {
            let r = Rect::new(opt_x, y, 210.0, 30.0);
            opt_x = r.right() + Self::GAP;
            Some(r)
        } else {
            None
        };
        let hidden_btn = Rect::new(opt_x, y, 124.0, 30.0);
        let msg_x = hidden_btn.right() + Self::GAP;
        let message_rect = Rect::new(msg_x, y, (card.right() - Self::PAD - msg_x).max(40.0), 30.0);
        y += 30.0 + Self::GAP;

        let new_folder_btn = Rect::new(x0, y, 110.0, 30.0);
        let accept_btn = Rect::new(card.right() - Self::PAD - 92.0, y, 92.0, 30.0);
        let cancel_btn = Rect::new(accept_btn.x - Self::GAP - 92.0, y, 92.0, 30.0);

        ChooserLayout {
            card,
            back_btn,
            forward_btn,
            up_btn,
            path_bar,
            places_rect,
            entries_rect,
            entries_header,
            entries_body,
            name_box,
            filter_btn,
            hidden_btn,
            message_rect,
            new_folder_btn,
            cancel_btn,
            accept_btn,
        }
    }

    /// Where the folders of the path are, with room at the end for a press that begins to type it.
    fn crumb_pieces(&self, font: &Font, bar: Rect) -> Vec<controls::Crumb> {
        let labels: Vec<_> = self.crumbs.iter().map(|crumb| &*crumb.label).collect();
        let room = Rect::new(bar.x + space::TIGHT, bar.y, (bar.width - space::TIGHT - space::APART).max(0.0), bar.height);
        crumbs(font, text::SIDE, &labels, room)
    }

    fn emit_outcome(&self, ctx: &mut EventCtx, outcome: FileOutcome) {
        match outcome {
            FileOutcome::Picked(path) => {
                ctx.emit(Action::Submitted(path.clone()));
                ctx.emit(Action::Custom(format!("file_chooser.accept:{path}")));
            }
            FileOutcome::Cancelled => {
                ctx.emit(Action::Custom("file_chooser.cancel".to_string()));
            }
        }
    }

    /// How far the list can scroll, given the height of its body.
    fn max_scroll(&self, body_h: f32) -> f32 {
        (self.rows.len() as f32 * Self::ROW_H - body_h).max(0.0)
    }

    /// How far the list is scrolled as it is shown and hit: what was set (the body was not known then, so past the
    /// end it may be) held to where the list ends.
    fn shown_scroll(&self, body_h: f32) -> f32 {
        self.scroll_y.clamp(0.0, self.max_scroll(body_h))
    }

    /// Scrolls the list by a wheel or trackpad: notches ease, a trackpad moves it by the pixel and
    /// stretches it past the ends under the fingers.
    fn wheel(&mut self, scroll: &Scroll, body_h: f32, time: f64) {
        let max = self.max_scroll(body_h);
        let speed = Appearance::motion_speed();
        match scroll.unit {
            ScrollUnit::Lines => {
                let by = -scroll.delta.y * Self::ROW_H * 2.0;
                if speed <= 0.0 {
                    self.scroll_ease.stop();
                    self.scroll_y = (self.scroll_y + by).clamp(0.0, max);
                } else {
                    self.scroll_ease.wheel(self.scroll_y, by, max);
                }
            }
            ScrollUnit::Pixels | ScrollUnit::Pages => {
                let page = scroll.unit == ScrollUnit::Pages;
                let pixels = if page {
                    scroll.delta.y * body_h
                } else {
                    scroll.delta.y
                };
                let held = scroll.phase == ScrollPhase::Touching;
                let gliding = scroll.phase == ScrollPhase::Momentum;
                let dt = (time - self.last_wheel).clamp(1.0 / 240.0, 0.25) as f32;
                self.scroll_ease.precise(
                    &mut self.scroll_y,
                    -pixels,
                    max,
                    body_h,
                    speed,
                    held,
                    gliding,
                    dt,
                    page,
                );
            }
        }
        self.last_wheel = time;
    }

    /// The finger or pen moved over the list: scrolls with it once it is no longer a tap. Says whether
    /// the move was a scroll.
    fn touch_move(&mut self, id: u64, y: f32, time: f64, body_h: f32, ctx: &mut EventCtx) -> bool {
        let Some(mut touch) = self.touch.filter(|t| t.id == id) else {
            return false;
        };
        if !touch.dragging {
            if (y - touch.start_y).abs() < 8.0 {
                return false;
            }
            touch.dragging = true;
            self.scroll_ease.stop();
            ctx.capture();
        }
        let max = self.max_scroll(body_h);
        let dt = (time - touch.last_time).max(1.0 / 240.0) as f32;
        let dy = y - touch.last_y;
        self.scroll_ease.precise(
            &mut self.scroll_y,
            -dy,
            max,
            body_h,
            Appearance::motion_speed(),
            true,
            false,
            dt,
            false,
        );
        let instant = -dy / dt;
        touch.velocity = if touch.velocity == 0.0 {
            instant
        } else {
            touch.velocity * 0.4 + instant * 0.6
        };
        touch.last_y = y;
        touch.last_time = time;
        self.touch = Some(touch);
        true
    }

    /// The finger lifted: a flick eases the list on to where it would have coasted to.
    fn touch_end(
        &mut self,
        id: u64,
        time: f64,
        lifted: bool,
        body_h: f32,
        ctx: &mut EventCtx,
    ) -> bool {
        let Some(touch) = self.touch.take().filter(|t| t.id == id) else {
            return false;
        };
        if !touch.dragging {
            return false;
        }
        ctx.release();
        if lifted && time - touch.last_time < 0.1 && Appearance::motion_speed() > 0.0 {
            let max = self.max_scroll(body_h);
            let coast = touch.velocity.clamp(-6000.0, 6000.0) * 0.35;
            if coast.abs() > 20.0 {
                self.scroll_ease
                    .to((self.scroll_y + coast).clamp(0.0, max), max);
            }
        }
        true
    }

    /// Moves what Tab is on to the next part of the chooser: the path while it is typed in, the places, the
    /// entries, the name.
    fn step_focus(&mut self, backward: bool) {
        let mut order = vec![
            ChooserFocus::Places,
            ChooserFocus::Entries,
            ChooserFocus::Name,
        ];
        if self.editing_path {
            order.insert(0, ChooserFocus::Path);
        }
        let at = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if backward {
            (at + order.len() - 1) % order.len()
        } else {
            (at + 1) % order.len()
        };
        self.focus = order[next];
        match self.focus {
            ChooserFocus::Name => self.name_input.select_all(),
            ChooserFocus::Path => self.path_input.select_all(),
            _ => {}
        }
    }

    fn ensure_row_visible(&mut self, body_h: f32) {
        self.scroll_ease.stop();
        let Some(idx) = self.selected_row else {
            return;
        };
        let top = idx as f32 * Self::ROW_H;
        let bottom = top + Self::ROW_H;
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if bottom > self.scroll_y + body_h {
            self.scroll_y = (bottom - body_h).max(0.0);
        }
        let max_scroll = (self.rows.len() as f32 * Self::ROW_H - body_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
    }
}

fn is_rooted_path(path: &str) -> bool {
    let p = path.trim();
    p.starts_with('/')
        || p.starts_with('\\')
        || (p.len() >= 2 && p.as_bytes()[0].is_ascii_alphabetic() && p.as_bytes()[1] == b':')
}

impl Widget for FileChooser {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        if !self.open {
            return Vec2::ZERO;
        }
        if self.modal && available.x > 0.0 && available.y > 0.0 {
            available
        } else {
            Vec2::new(Self::CARD_W, Self::CARD_H)
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.open {
            return;
        }
        let t = ctx.theme;
        if self.modal {
            ctx.canvas
                .fill_rect(ctx.bounds, Color::rgba(0.0, 0.0, 0.0, SCRIM_ALPHA));
        }
        let lo = self.layout(ctx.bounds);
        paint_ground(ctx, lo.card);
        let title = Rect::new(lo.card.x + Self::PAD, lo.card.y + Self::PAD, lo.card.width - Self::PAD * 2.0, 26.0);
        parts::word(ctx.canvas, &ctx.font.semibold(), title, &self.title, text::HEAD, t.ink());

        for (rect, sign, enabled) in [
            (lo.back_btn, Icon::ARROW_LEFT, self.can_go_back()),
            (lo.forward_btn, Icon::ARROW_RIGHT, self.can_go_forward()),
            (lo.up_btn, Icon::ARROW_UP, self.fs.parent(&self.folder).is_some()),
        ] {
            paint_button(ctx, rect, Face::icon(sign), Variant::Ghost, State::Rest.unless_off(!enabled), false);
        }

        // Path bar / Breadcrumbs.
        if self.editing_path {
            let mut input = self.path_input.clone();
            input.paint(
                ctx.canvas,
                ctx.font,
                t,
                lo.path_bar,
                text::NAME,
                ctx.focused && self.focus == ChooserFocus::Path,
                false,
            );
        } else {
            parts::field(ctx.canvas, t, lo.path_bar, true, State::Rest);
            let labels: Vec<_> = self.crumbs.iter().map(|crumb| &*crumb.label).collect();
            let shown = self.crumb_pieces(ctx.font, lo.path_bar);
            paint_crumbs(ctx.canvas, ctx.font, t, text::SIDE, &labels, &shown, None);
        }

        // The places at the left stand on the ground of the dialog, the list has one of its own.
        let round = t.radius(corner::FIELD);
        ctx.canvas.clipped(lo.places_rect, |c| {
            for (i, place) in self.places.iter().enumerate() {
                let row = Rect::new(
                    lo.places_rect.x,
                    lo.places_rect.y + space::TIGHT + i as f32 * Self::ROW_H,
                    lo.places_rect.width,
                    Self::ROW_H,
                );
                if row.y > lo.places_rect.bottom() {
                    break;
                }
                let is_here = self.fs.same_path(&place.path, &self.folder);
                if is_here {
                    parts::row(c, t, row, true, 0.0);
                }
                let ink = if is_here { t.chosen_ink() } else { t.ink() };
                let room = row.inset(Insets::symmetric(space::GAP, 0.0));
                parts::word(c, ctx.font, room, &place.label, text::NAME, ink);
            }
        });

        ctx.canvas.rounded_rect(lo.entries_rect, round, t.field());
        let size_w = 72.0;
        let mod_w = 110.0;
        let name_col_w = (lo.entries_rect.width - size_w - mod_w - 16.0).max(80.0);
        let h_pad = lo.entries_header.inset(Insets::symmetric(space::INNER, 0.0));
        for (name, x, width) in [
            ("Name", 0.0, name_col_w),
            ("Size", name_col_w, size_w),
            ("Modified", name_col_w + size_w, mod_w),
        ] {
            let room = Rect::new(h_pad.x + x, h_pad.y, width, h_pad.height);
            parts::word(ctx.canvas, ctx.font, room, name, text::SMALL, t.quiet());
        }
        parts::rule(ctx.canvas, t, lo.entries_header.x, lo.entries_header.bottom() - line::THIN, lo.entries_header.width);

        ctx.canvas.clipped(lo.entries_body, |c| {
            if self.rows.is_empty() && !self.empty_note.is_empty() {
                parts::word_in_middle(c, ctx.font, lo.entries_body, &self.empty_note, text::NAME, t.quiet());
                return;
            }
            let scroll = self.shown_scroll(lo.entries_body.height) + self.scroll_ease.over.stretch;
            for (i, row_item) in self.rows.iter().enumerate() {
                let y = lo.entries_body.y + i as f32 * Self::ROW_H - scroll;
                if y + Self::ROW_H < lo.entries_body.y || y > lo.entries_body.bottom() {
                    continue;
                }
                let row_r = Rect::new(lo.entries_body.x + space::HAIR, y, lo.entries_body.width - space::HAIR * 2.0, Self::ROW_H);
                let is_chosen = self.selected_row == Some(i);
                if is_chosen {
                    parts::row(c, t, row_r, true, 0.0);
                }
                let (ink, quiet) = if is_chosen { (t.chosen_ink(), t.chosen_ink()) } else { (t.ink(), t.quiet()) };
                let sign_r = Rect::new(row_r.x + space::NEAR, row_r.y, icon::USUAL, row_r.height);
                files::sign(c, t, sign_r, &row_item.label, row_item.kind == FileEntryKind::Directory);
                let display = if row_item.is_up { ".." } else { row_item.label.trim_end_matches('/') };
                let name_x = sign_r.right() + space::NEAR;
                let name_end = row_r.x + space::INNER + name_col_w;
                let n_r = Rect::new(name_x, row_r.y, (name_end - name_x - space::INNER).max(40.0), row_r.height);
                parts::word(c, ctx.font, n_r, display, text::NAME, ink);
                for (words, x, width) in [(&row_item.size_text, 0.0, size_w), (&row_item.modified_text, size_w, mod_w)] {
                    parts::word(c, ctx.font, Rect::new(name_end + x, row_r.y, width, row_r.height), words, text::SIDE, quiet);
                }
            }
        });

        // Name box.
        let mut name_in = self.name_input.clone();
        name_in.paint(
            ctx.canvas,
            ctx.font,
            t,
            lo.name_box,
            text::NAME,
            ctx.focused && self.focus == ChooserFocus::Name,
            false,
        );

        let usual = State::Rest;
        if let Some(fr) = lo.filter_btn {
            parts::field(ctx.canvas, t, fr, true, usual);
            let (room, arrow) = (fr.inset(Insets::symmetric(space::INNER, 0.0)), Rect::new(fr.right() - fr.height, fr.y, fr.height, fr.height));
            let room = Rect::new(room.x, room.y, (arrow.x - room.x).max(0.0), room.height);
            parts::word(ctx.canvas, ctx.font, room, self.filter_name(), text::NAME, t.ink());
            parts::sign(ctx.canvas, arrow, Icon::DOWN, icon::ARROW, t.quiet());
        }
        let hidden = if self.show_hidden { Variant::Chosen } else { Variant::Secondary };
        paint_button(ctx, lo.hidden_btn, Face::text("Hidden files"), hidden, usual, false);
        parts::word(ctx.canvas, ctx.font, lo.message_rect, &self.message, text::SIDE, t.held());
        paint_button(ctx, lo.new_folder_btn, Face::text("New folder"), Variant::Secondary, usual, false);
        paint_button(ctx, lo.cancel_btn, Face::text("Cancel"), Variant::Secondary, usual, false);
        paint_button(ctx, lo.accept_btn, Face::text(self.accept_label()), Variant::Primary, usual, false);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.open || !ctx.enabled {
            return;
        }
        let lo = self.layout(ctx.bounds);

        // Mouse side buttons Back/Forward.
        if let InputEvent::Pointer(p) = &event.event {
            if p.phase == Phase::Down {
                if p.button == MouseButton::Button4 {
                    if self.go_back() {
                        ctx.redraw();
                    }
                    ctx.consume();
                    return;
                }
                if p.button == MouseButton::Button5 {
                    if self.go_forward() {
                        ctx.redraw();
                    }
                    ctx.consume();
                    return;
                }
            }
        }

        if let InputEvent::Scroll(scroll) = &event.event {
            if lo.entries_body.contains(event.mouse) || self.modal {
                self.wheel(scroll, lo.entries_body.height, event.time);
                ctx.redraw();
                ctx.consume();
                return;
            }
        }

        // A finger on the entries scrolls them once it moves, after having selected what it landed on.
        if let InputEvent::Pointer(p) = &event.event {
            if p.kind != PointerKind::Mouse {
                match p.phase {
                    Phase::Down if lo.entries_body.contains(p.position) => {
                        self.scroll_ease.stop();
                        self.touch = Some(ChooserTouch {
                            id: p.id,
                            start_y: p.position.y,
                            last_y: p.position.y,
                            last_time: event.time,
                            velocity: 0.0,
                            dragging: false,
                        });
                    }
                    Phase::Move => {
                        if self.touch_move(
                            p.id,
                            p.position.y,
                            event.time,
                            lo.entries_body.height,
                            ctx,
                        ) {
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        let lifted = p.phase == Phase::Up;
                        if self.touch_end(p.id, event.time, lifted, lo.entries_body.height, ctx) {
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }

        if let Some(pos) = is_left_pointer_down(event) {
            ctx.focus();
            if lo.back_btn.contains(pos) {
                self.go_back();
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.forward_btn.contains(pos) {
                self.go_forward();
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.up_btn.contains(pos) {
                self.go_up();
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.path_bar.contains(pos) {
                if !self.editing_path {
                    let shown = self.crumb_pieces(&ctx.font, lo.path_bar);
                    if let Some(idx) = shown.iter().find(|piece| piece.place.contains(pos)).and_then(|piece| piece.index) {
                        self.press_crumb(idx);
                        ctx.redraw();
                        ctx.consume();
                        return;
                    }
                    self.editing_path = true;
                    self.path_input.set_text(&self.folder);
                    self.path_input.select_all();
                } else {
                    self.path_input
                        .handle_pointer_down(lo.path_bar, pos, &ctx.font, text::NAME);
                }
                self.focus = ChooserFocus::Path;
                ctx.redraw();
                ctx.consume();
                return;
            }
            self.editing_path = false;

            if lo.places_rect.contains(pos) {
                let idx = ((pos.y - (lo.places_rect.y + 4.0)) / Self::ROW_H) as isize;
                if idx >= 0 && (idx as usize) < self.places.len() {
                    let p = self.places[idx as usize].path.clone();
                    self.go_to(&p);
                }
                self.focus = ChooserFocus::Places;
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.entries_body.contains(pos) {
                if let Some(idx) = self.entry_at_point(ctx.bounds, pos) {
                    let is_double = self.last_click.is_some_and(|(prev, t)| {
                        prev == idx && (0.0..=DOUBLE_CLICK_SECS).contains(&(event.time - t))
                    });
                    self.last_click = Some((idx, event.time));
                    self.focus = ChooserFocus::Entries;
                    if is_double {
                        self.last_click = None;
                        if let Some(out) = self.activate_index(idx) {
                            self.emit_outcome(ctx, out);
                        }
                    } else {
                        self.choose_index(idx);
                    }
                }
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.name_box.contains(pos) {
                self.focus = ChooserFocus::Name;
                self.name_input
                    .handle_pointer_down(lo.name_box, pos, &ctx.font, text::NAME);
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.filter_btn.is_some_and(|r| r.contains(pos)) {
                let next = (self.filter_index + 1) % self.filters.len().max(1);
                self.set_filter_index(next);
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.hidden_btn.contains(pos) {
                self.set_show_hidden(!self.show_hidden);
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.new_folder_btn.contains(pos) {
                if self.naming_folder {
                    let folder_name = self.name_input.text.clone();
                    self.make_new_folder(&folder_name);
                } else {
                    self.begin_new_folder();
                }
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.cancel_btn.contains(pos) {
                let out = self.cancel();
                self.emit_outcome(ctx, out);
                ctx.redraw();
                ctx.consume();
                return;
            }
            if lo.accept_btn.contains(pos) {
                if let Some(out) = self.accept() {
                    self.emit_outcome(ctx, out);
                }
                ctx.redraw();
                ctx.consume();
                return;
            }
            if self.modal {
                ctx.consume();
            }
            return;
        }

        if is_pointer_up(event).is_some() && self.modal {
            ctx.consume();
            return;
        }

        if let InputEvent::Key {
            key: Key::Tab,
            down: true,
            ..
        } = &event.event
        {
            self.step_focus(event.modifiers.shift);
            ctx.redraw();
            ctx.consume();
            return;
        }

        if self.editing_path && self.focus == ChooserFocus::Path {
            match self.path_input.handle_event(ctx, event, |_| true) {
                LineKeyOutcome::Edited => {
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                LineKeyOutcome::Submitted => {
                    let typed = self.path_input.text.clone();
                    if let Some(out) = self.type_path(&typed) {
                        self.emit_outcome(ctx, out);
                    }
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                LineKeyOutcome::Cancelled => {
                    self.editing_path = false;
                    self.path_input.set_text(&self.folder);
                    self.focus = ChooserFocus::Name;
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                LineKeyOutcome::Copied | LineKeyOutcome::Moved | LineKeyOutcome::Composing => {
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                LineKeyOutcome::None => {}
            }
        }

        if let InputEvent::Key {
            key, down: true, ..
        } = &event.event
        {
            if *key == Key::Escape {
                if self.editing_path {
                    self.editing_path = false;
                    self.path_input.set_text(&self.folder);
                } else if self.naming_folder {
                    self.stop_naming();
                } else {
                    let out = self.cancel();
                    self.emit_outcome(ctx, out);
                }
                ctx.redraw();
                ctx.consume();
                return;
            }
            if *key == Key::Up && event.modifiers.alt && !self.naming_folder {
                self.go_up();
                ctx.redraw();
                ctx.consume();
                return;
            }
            if *key == Key::Backspace
                && self.focus == ChooserFocus::Name
                && self.name_input.text.is_empty()
                && !self.naming_folder
            {
                self.go_up();
                ctx.redraw();
                ctx.consume();
                return;
            }
            match key {
                Key::Up => {
                    self.step_selection(-1);
                    self.ensure_row_visible(lo.entries_body.height);
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                Key::Down => {
                    self.step_selection(1);
                    self.ensure_row_visible(lo.entries_body.height);
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                Key::PageUp => {
                    self.step_selection(-10);
                    self.ensure_row_visible(lo.entries_body.height);
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                Key::PageDown => {
                    self.step_selection(10);
                    self.ensure_row_visible(lo.entries_body.height);
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                Key::Enter | Key::KeypadEnter => {
                    if self.keyed {
                        if let Some(idx) = self.selected_row {
                            if let Some(out) = self.activate_index(idx) {
                                self.emit_outcome(ctx, out);
                            }
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }
                    }
                    if let Some(out) = self.accept() {
                        self.emit_outcome(ctx, out);
                    }
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                _ => {}
            }
        }

        if self.focus == ChooserFocus::Name {
            match self.name_input.handle_event(ctx, event, |_| true) {
                LineKeyOutcome::Edited => {
                    self.seek_from_name();
                    ctx.redraw();
                    ctx.consume();
                }
                LineKeyOutcome::Submitted => {
                    if let Some(out) = self.accept() {
                        self.emit_outcome(ctx, out);
                    }
                    ctx.redraw();
                    ctx.consume();
                }
                LineKeyOutcome::Copied | LineKeyOutcome::Moved | LineKeyOutcome::Composing => {
                    ctx.redraw();
                    ctx.consume();
                }
                LineKeyOutcome::Cancelled | LineKeyOutcome::None => {}
            }
        }
    }

    fn focusable(&self) -> bool {
        self.open
    }

    /// Tab steps through the parts of the chooser (places, entries, name) and stays inside it.
    fn wants_tab(&self) -> bool {
        self.open
    }

    fn accepts_scroll(&self) -> bool {
        self.open
    }

    fn accepts_text(&self) -> bool {
        self.open
            && (self.focus == ChooserFocus::Name
                || (self.editing_path && self.focus == ChooserFocus::Path))
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if !self.open {
            return None;
        }
        if self.touch.is_some_and(|t| t.dragging) {
            return Some(Cursor::Grabbing);
        }
        let lo = self.layout(bounds);
        let buttons = [
            lo.back_btn,
            lo.forward_btn,
            lo.up_btn,
            lo.hidden_btn,
            lo.new_folder_btn,
            lo.cancel_btn,
            lo.accept_btn,
        ];
        if buttons.iter().any(|r| r.contains(point))
            || lo.filter_btn.is_some_and(|r| r.contains(point))
            || lo.places_rect.contains(point)
        {
            return Some(Cursor::Pointer);
        }
        if lo.path_bar.contains(point) {
            return Some(if self.editing_path {
                Cursor::Text
            } else {
                Cursor::Pointer
            });
        }
        if lo.name_box.contains(point) {
            return Some(Cursor::Text);
        }
        if lo.entries_body.contains(point) {
            return self.entry_at_point(bounds, point).map(|_| Cursor::Pointer);
        }
        None
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if !self.open {
            return;
        }
        let lo = self.layout(ctx.bounds);
        let max = self.max_scroll(lo.entries_body.height);
        let speed = Appearance::motion_speed();
        let (before, stretch) = (self.scroll_y, self.scroll_ease.over.stretch);
        self.scroll_ease.clamp(max);
        self.scroll_y = self.scroll_ease.step(self.scroll_y, dt, speed).clamp(0.0, max);
        if speed <= 0.0 {
            self.scroll_ease.stop();
        } else {
            let held = self.touch.is_some_and(|t| t.dragging);
            self.scroll_ease.over.step(dt.max(0.0), speed, held, false);
        }
        let _ = self.scroll_ease.take_needs_frame();
        if self.scroll_ease.needs_frame() {
            ctx.request_smooth();
        }
        // The list may have grown shorter than where it was scrolled to (a folder with less in it, a bigger window)
        self.scroll_y = self.scroll_y.clamp(0.0, max);
        if self.scroll_y != before
            || self.scroll_ease.over.stretch != stretch
            || self.scroll_ease.goal.is_some()
            || self.scroll_ease.over.active()
        {
            ctx.redraw();
        }
        if ctx.focused {
            match self.focus {
                ChooserFocus::Name => {
                    ctx.set_ime_area(self.name_input.caret_rect(lo.name_box, &ctx.font, text::NAME));
                }
                ChooserFocus::Path if self.editing_path => {
                    ctx.set_ime_area(self.path_input.caret_rect(lo.path_bar, &ctx.font, text::NAME));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use horizon_input::Modifiers;

    fn test_font() -> Font {
        Font::inter()
    }

    fn make_ctx(bounds: Rect, viewport: Rect, focused: bool) -> EventCtx {
        EventCtx::new(bounds, viewport, focused, true, false, true, test_font())
    }

    fn ev(input: InputEvent) -> Event {
        Event {
            time: 0.0,
            event: input,
            modifiers: Modifiers::default(),
            mouse: Vec2::ZERO,
        }
    }

    fn ev_at(time: f64, input: InputEvent) -> Event {
        Event {
            time,
            event: input,
            modifiers: Modifiers::default(),
            mouse: Vec2::ZERO,
        }
    }

    fn ev_mods(input: InputEvent, modifiers: Modifiers) -> Event {
        Event {
            time: 0.0,
            event: input,
            modifiers,
            mouse: Vec2::ZERO,
        }
    }

    #[test]
    fn scrim_absorbs_scroll_and_optionally_dismisses() {
        let vp = Rect::new(0.0, 0.0, 800.0, 600.0);
        let mut scrim = Scrim::dismissible();
        let mut ctx = make_ctx(vp, vp, true);
        scrim.event(
            &mut ctx,
            &ev(InputEvent::Scroll(horizon_input::Scroll::lines(Vec2::Y))),
        );
        assert!(ctx.consumed());

        let mut ctx2 = make_ctx(vp, vp, true);
        scrim.event(
            &mut ctx2,
            &ev(InputEvent::mouse(
                MouseButton::Left,
                true,
                Vec2::new(10.0, 10.0),
            )),
        );
        assert!(ctx2.consumed());
        let actions = ctx2.take_actions();
        assert!(actions.contains(&Action::Custom("scrim.dismiss".into())));
        assert!(actions.contains(&Action::Pressed));
    }

    #[test]
    fn dialog_defaults_risky_focus_and_escape_enter() {
        let vp = Rect::new(0.0, 0.0, 1024.0, 768.0);
        let font = test_font();

        // Standard confirm: choice 0 is primary and initially focused.
        let mut confirm = Dialog::confirm("Save changes", "Save before closing?", "Save", "Cancel");
        assert_eq!(confirm.primary_button(), Some(0));
        assert_eq!(confirm.focused_button(), 0);
        let rects = confirm.button_rects(&font, vp);
        // Right-to-left: choice 0 ("Save") is rightmost, choice 1 ("Cancel") is to its left.
        assert!(rects[0].x > rects[1].x);

        let mut ctx = make_ctx(vp, vp, true);
        confirm.event(&mut ctx, &ev(InputEvent::key(Key::Escape, true)));
        assert!(!confirm.is_open());
        assert_eq!(
            confirm.outcome(),
            Some(&DialogOutcome::Choice {
                index: 1,
                label: "Cancel".to_string()
            })
        );
        assert!(ctx.consumed());

        // Risky first choice: no primary accent, focus starts on last/safe choice ("Cancel").
        let mut danger =
            Dialog::danger_confirm("Delete", "Remove file forever?", "Delete", "Cancel");
        assert_eq!(danger.primary_button(), None);
        assert_eq!(danger.focused_button(), 1);

        let mut ctx2 = make_ctx(vp, vp, true);
        danger.event(&mut ctx2, &ev(InputEvent::key(Key::Enter, true)));
        assert_eq!(
            danger.outcome(),
            Some(&DialogOutcome::Choice {
                index: 1,
                label: "Cancel".to_string()
            })
        );

        // Reopen, move focus left/right to choice 0, click it with pointer.
        danger.reopen();
        assert!(danger.is_open());
        let rects = danger.button_rects(&font, vp);
        let center0 = rects[0].center();
        let mut ctx3 = make_ctx(vp, vp, true);
        danger.event(
            &mut ctx3,
            &ev(InputEvent::mouse(MouseButton::Left, true, center0)),
        );
        danger.event(
            &mut ctx3,
            &ev(InputEvent::mouse(MouseButton::Left, false, center0)),
        );
        assert_eq!(
            danger.outcome(),
            Some(&DialogOutcome::Choice {
                index: 0,
                label: "Delete".to_string()
            })
        );
    }

    #[test]
    fn dialog_popup_outside_press_placement_and_shake() {
        let vp = Rect::new(0.0, 0.0, 640.0, 480.0);
        let font = test_font();
        let mut popup = Dialog::popup("Quick", "Dismiss on outside click", vec![]);
        assert_eq!(popup.choices().len(), 1);
        assert_eq!(popup.choices()[0].label, "OK");

        // Place near bottom edge so it flips above.
        popup.place_at(Vec2::new(600.0, 470.0), 18.0);
        let card = popup.card_rect(&font, vp);
        assert!(card.right() <= vp.right() + 0.01);
        assert!(card.bottom() <= 470.0 + 0.01);

        // Outside press cancels and sets cancelled_outside.
        let mut ctx = make_ctx(vp, vp, true);
        popup.event(
            &mut ctx,
            &ev(InputEvent::mouse(
                MouseButton::Left,
                true,
                Vec2::new(5.0, 5.0),
            )),
        );
        assert!(!popup.is_open());
        assert!(popup.cancelled_outside());
        assert!(ctx.consumed());

        // Modal dialog blocks outside click without closing.
        let mut modal = Dialog::info("Modal", "Wait");
        let mut ctx_m = make_ctx(vp, vp, true);
        modal.event(
            &mut ctx_m,
            &ev(InputEvent::mouse(
                MouseButton::Left,
                true,
                Vec2::new(5.0, 5.0),
            )),
        );
        assert!(modal.is_open());
        assert!(!modal.cancelled_outside());
        assert!(ctx_m.consumed());

        // Shake oscillates and settles back to 0.
        modal.shake();
        let mut ctx_t = make_ctx(vp, vp, true);
        modal.tick(&mut ctx_t, 0.03);
        assert!(modal.shake_offset_x().abs() > 0.0);
        for _ in 0..20 {
            modal.tick(&mut ctx_t, 0.03);
        }
        assert_eq!(modal.shake_offset_x(), 0.0);

        // Paint produces canvas quads cleanly.
        let mut canvas = Canvas::new();
        let theme = Theme::dark();
        let mut pctx = Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds: vp,
            viewport: vp,
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        modal.paint(&mut pctx);
        assert!(!canvas.is_empty());
    }

    #[test]
    fn option_picker_steps_and_wraps() {
        let mut picker = OptionPicker::new(["Dark", "Light", "Graphite"]);
        let bounds = Rect::new(0.0, 0.0, 220.0, 32.0);
        assert_eq!(picker.value(), "Dark");

        let mut ctx = make_ctx(bounds, bounds, true);
        // Click left half -> wraps to Graphite.
        picker.event(
            &mut ctx,
            &ev(InputEvent::mouse(
                MouseButton::Left,
                false,
                Vec2::new(20.0, 16.0),
            )),
        );
        assert_eq!(picker.value(), "Graphite");
        assert!(ctx.take_actions().contains(&Action::Selected(2)));

        // Key Right -> wraps back to Dark.
        let mut ctx2 = make_ctx(bounds, bounds, true);
        picker.event(&mut ctx2, &ev(InputEvent::key(Key::Right, true)));
        assert_eq!(picker.value(), "Dark");
    }

    #[test]
    fn color_picker_hex_conversions_pointer_drag_and_hex_input() {
        // Hex parsing & formatting.
        assert_eq!(color_from_hex("#f80"), Some(Color::rgb8(255, 136, 0)));
        assert_eq!(
            color_from_hex("112233"),
            Some(Color::rgb8(0x11, 0x22, 0x33))
        );
        assert_eq!(
            color_from_hex("#11223380"),
            Some(Color::rgba8(0x11, 0x22, 0x33, 0x80))
        );
        assert_eq!(color_from_hex("not-hex"), None);
        assert_eq!(color_to_hex(Color::rgb8(0x12, 0xAB, 0x05)), "#12AB05");
        assert_eq!(
            color_to_hex(Color::rgba8(0x12, 0xAB, 0x05, 0x80)),
            "#12AB0580"
        );
        assert_eq!(classify_gamut(Color::rgb(2.0, 0.5, 0.5)), "HDR");

        let orig = Color::rgb8(40, 80, 160);
        let mut cp = ColorPicker::new(orig).with_original(Some(orig));
        let bounds = Rect::new(0.0, 0.0, 360.0, 270.0);

        // Drag Hue bar to ~0.33 (green) and keep dragging outside bounds.
        let hue_r = cp.hue_bounds(bounds);
        let mut ctx = make_ctx(bounds, bounds, true);
        cp.event(
            &mut ctx,
            &ev(InputEvent::mouse(
                MouseButton::Left,
                true,
                Vec2::new(hue_r.x + hue_r.width * 0.33, hue_r.center().y),
            )),
        );
        assert!(cp.is_dragging());
        // Drag Shade field -> top-right (full saturation & full brightness).
        cp.event(
            &mut ctx,
            &ev(InputEvent::mouse(MouseButton::Left, false, Vec2::ZERO)),
        );
        assert!(!cp.is_dragging());

        let shade_r = cp.shade_bounds(bounds);
        cp.event(
            &mut ctx,
            &ev(InputEvent::mouse(
                MouseButton::Left,
                true,
                Vec2::new(shade_r.x + 10.0, shade_r.y + 10.0),
            )),
        );
        // Drag far right & top (outside widget bounds) -> clamps to sat=1.0, brightness=1.0.
        cp.event(
            &mut ctx,
            &ev(InputEvent::moved(Vec2::new(
                shade_r.right() + 50.0,
                shade_r.y - 20.0,
            ))),
        );
        cp.event(
            &mut ctx,
            &ev(InputEvent::mouse(MouseButton::Left, false, Vec2::ZERO)),
        );
        assert!((cp.saturation() - 1.0).abs() < 1e-4);
        assert!((cp.brightness() - 1.0).abs() < 1e-4);
        assert!(cp.color() != orig);

        // Click Original swatch half restores original color.
        let orig_r = cp.original_bounds(bounds).unwrap();
        cp.event(
            &mut ctx,
            &ev(InputEvent::mouse(MouseButton::Left, true, orig_r.center())),
        );
        cp.event(
            &mut ctx,
            &ev(InputEvent::mouse(MouseButton::Left, false, orig_r.center())),
        );
        assert_eq!(cp.color().to_rgba8(), orig.to_rgba8());

        // Click hex input, select all, type #FF0080, submit, then test invalid + Escape revert.
        let hex_r = cp.hex_bounds(bounds).unwrap();
        cp.event(
            &mut ctx,
            &ev(InputEvent::mouse(
                MouseButton::Left,
                true,
                Vec2::new(hex_r.right() - 10.0, hex_r.center().y),
            )),
        );
        assert!(cp.is_hex_focused());
        let primary = Modifiers {
            control: !crate::display::PRIMARY_IS_COMMAND,
            super_key: crate::display::PRIMARY_IS_COMMAND,
            ..Modifiers::default()
        };
        cp.event(
            &mut ctx,
            &ev_mods(InputEvent::key(Key::A, true), primary),
        );
        cp.event(&mut ctx, &ev(InputEvent::Text("#FF0080".into())));
        assert!(!cp.is_hex_invalid());
        assert_eq!(cp.color().to_rgba8(), [255, 0, 128, 255]);

        let mut ctx_sub = make_ctx(bounds, bounds, true);
        cp.event(&mut ctx_sub, &ev(InputEvent::key(Key::Enter, true)));
        assert!(
            ctx_sub
                .take_actions()
                .contains(&Action::Submitted("#FF0080".into()))
        );

        // Type invalid char / partial string -> flagged invalid, Escape reverts.
        cp.event(
            &mut ctx,
            &ev_mods(InputEvent::key(Key::A, true), primary),
        );
        cp.event(&mut ctx, &ev(InputEvent::Text("12".into())));
        assert!(cp.is_hex_invalid());
        cp.event(&mut ctx, &ev(InputEvent::key(Key::Escape, true)));
        assert!(!cp.is_hex_focused());
        assert!(!cp.is_hex_invalid());
        assert_eq!(cp.hex_text(), "#FF0080");

        // Paint smoke check.
        let font = test_font();
        let mut canvas = Canvas::new();
        let theme = Theme::dark();
        let mut pctx = Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds,
            viewport: bounds,
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        cp.paint(&mut pctx);
        assert!(!canvas.is_empty());
    }

    #[test]
    fn color_picker_dialog_confirm_and_cancel() {
        let vp = Rect::new(0.0, 0.0, 800.0, 600.0);
        let orig = Color::rgb8(10, 20, 30);
        let mut dlg = ColorPickerDialog::new("Pick color", orig);
        dlg.picker_mut().set_color(Color::rgb8(200, 100, 50));

        let mut ctx = make_ctx(vp, vp, true);
        dlg.event(&mut ctx, &ev(InputEvent::key(Key::Escape, true)));
        assert!(!dlg.is_open());
        assert_eq!(dlg.confirmed_color(), None);
        assert_eq!(dlg.picker().color().to_rgba8(), orig.to_rgba8());

        let mut dlg2 = ColorPickerDialog::new("Pick color", orig);
        dlg2.picker_mut().set_color(Color::rgb8(200, 100, 50));
        let mut ctx2 = make_ctx(vp, vp, true);
        dlg2.event(&mut ctx2, &ev(InputEvent::key(Key::Enter, true)));
        assert!(!dlg2.is_open());
        assert_eq!(
            dlg2.confirmed_color().map(|c| c.to_rgba8()),
            Some([200, 100, 50, 255])
        );
    }

    fn sample_mem_fs() -> MemoryFileSystem {
        let mut fs = MemoryFileSystem::new();
        fs.set_home("/home/alice");
        fs.add_place("Home", "/home/alice", "home");
        fs.add_place("Projects", "/projects", "root");
        fs.add_file("/home/alice/.secret", 42, Some("Today"));
        fs.add_file("/home/alice/notes.txt", 1200, Some("Today"));
        fs.add_file("/home/alice/sprite.png", 4500, Some("Yesterday"));
        fs.add_file("/home/alice/docs/readme.md", 800, None);
        fs.add_file("/projects/main.rs", 2500, None);
        fs
    }

    #[test]
    fn file_chooser_open_filter_hidden_nav_and_new_folder() {
        let vp = Rect::new(0.0, 0.0, 960.0, 680.0);
        let filters = vec![FileFilter::new("Images", "*.png;*.jpg")];
        let mut fc = FileChooser::in_memory(
            FileBrowseMode::Open,
            "Open File",
            "/home/alice",
            "",
            filters,
            sample_mem_fs(),
        );

        // Lists "..", folders first ("docs/"), then visible files ("notes.txt", "sprite.png").
        assert_eq!(fc.entries(), vec!["..", "docs/", "notes.txt", "sprite.png"]);

        // Hidden toggle reveals .secret.
        fc.set_show_hidden(true);
        assert!(fc.entries().contains(&".secret"));
        fc.set_show_hidden(false);

        // Filter "Images" hides notes.txt.
        fc.set_filter_index(1);
        assert_eq!(fc.entries(), vec!["..", "docs/", "sprite.png"]);
        fc.set_filter_index(0);

        // Type-to-seek highlights matching row.
        fc.set_name("spr");
        assert_eq!(fc.selected_entry(), Some("sprite.png"));

        // Enter into docs via path ~/docs, then Back / Forward.
        fc.type_path("~/docs");
        assert_eq!(fc.folder(), "/home/alice/docs");
        assert!(fc.can_go_back());
        assert!(fc.go_back());
        assert_eq!(fc.folder(), "/home/alice");
        assert!(fc.can_go_forward());
        assert!(fc.go_forward());
        assert_eq!(fc.folder(), "/home/alice/docs");

        // New folder: Escape stops naming without closing dialog.
        fc.begin_new_folder();
        assert!(fc.is_naming_folder());
        let mut ctx = make_ctx(vp, vp, true);
        fc.event(&mut ctx, &ev(InputEvent::key(Key::Escape, true)));
        assert!(!fc.is_naming_folder());
        assert!(fc.is_open());

        // Creating a new folder creates it in MemoryFileSystem and navigates into it.
        assert!(fc.make_new_folder("assets"));
        assert_eq!(fc.folder(), "/home/alice/docs/assets");
        assert!(fc.go_up());
        assert_eq!(fc.folder(), "/home/alice/docs");

        // Double-click readme.md row picks it.
        let lo = fc.layout(vp);
        let readme_idx = fc.entries().iter().position(|e| *e == "readme.md").unwrap();
        let click_pos = Vec2::new(
            lo.entries_body.x + 40.0,
            lo.entries_body.y + readme_idx as f32 * FileChooser::ROW_H + 10.0,
        );
        fc.event(
            &mut ctx,
            &ev_at(1.0, InputEvent::mouse(MouseButton::Left, true, click_pos)),
        );
        assert!(fc.is_open());
        fc.event(
            &mut ctx,
            &ev_at(1.1, InputEvent::mouse(MouseButton::Left, true, click_pos)),
        );
        assert!(!fc.is_open());
        assert_eq!(
            fc.outcome(),
            Some(&FileOutcome::Picked(
                "/home/alice/docs/readme.md".to_string()
            ))
        );
    }

    #[test]
    fn file_chooser_save_extension_overwrite_and_escape() {
        let vp = Rect::new(0.0, 0.0, 960.0, 680.0);
        let filters = vec![FileFilter::new("Images", "*.png")];
        let mut fc = FileChooser::in_memory(
            FileBrowseMode::Save,
            "Save Image",
            "/home/alice",
            "sprite",
            filters,
            sample_mem_fs(),
        );
        fc.set_filter_index(1);
        // "sprite" + ".png" exists -> first accept warns for confirmation.
        assert_eq!(fc.accept(), None);
        assert!(fc.message().contains("Save again"));
        assert!(fc.is_open());

        // Second accept confirms overwrite.
        let out = fc.accept();
        assert_eq!(
            out,
            Some(FileOutcome::Picked("/home/alice/sprite.png".to_string()))
        );
        assert!(!fc.is_open());

        // Folder mode Escape cancels.
        let mut folder_picker = FileChooser::in_memory(
            FileBrowseMode::Folder,
            "Choose Folder",
            "/home/alice",
            "",
            vec![],
            sample_mem_fs(),
        );
        let mut ctx = make_ctx(vp, vp, true);
        folder_picker.event(&mut ctx, &ev(InputEvent::key(Key::Escape, true)));
        assert_eq!(folder_picker.outcome(), Some(&FileOutcome::Cancelled));
        assert!(!folder_picker.is_open());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_filesystem_lists_and_creates_dirs() {
        let base =
            std::env::temp_dir().join(format!("horizon_ui_dialogs_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file_path = base.join("hello.txt");
        std::fs::write(&file_path, b"hello").unwrap();

        let mut fs = NativeFileSystem::with_roots([base.to_string_lossy().into_owned()]);
        let entries = fs.list_dir(&base.to_string_lossy()).unwrap();
        assert!(entries.iter().any(|e| e.name == "hello.txt" && e.size == 5));
        let created = fs.join(&base.to_string_lossy(), "sub");
        fs.create_dir(&created).unwrap();
        assert!(fs.is_dir(&created));

        let _ = std::fs::remove_dir_all(&base);
    }
}
