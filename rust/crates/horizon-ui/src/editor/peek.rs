//! A peek for a room between the lines: some code without leaving the line, with what it is above it and, beside it, a
//! list of the places it was looked for in. What is typed in the code is the host's to take over.
//!
//! The list has the keyboard first. The arrow keys show another place, Enter goes there, and Tab or a press goes to the
//! code. Escape closes the room from both.

use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_text::TextPosition;

use super::{CodeEditor, RangeHighlight};
use crate::lists::{LineList, ListLine};
use crate::look::{Face, Icon, State, Variant, height, line, parts, space, text};
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// How much of its width goes to the list, and the least and the most of that.
const LIST: f32 = 0.32;
const LIST_WIDTH: [f32; 2] = [180.0, 420.0];
/// Two presses on a place within this many seconds go there.
const DOUBLE: f64 = 0.4;
/// Lines above the one that is shown.
const BEFORE: usize = 2;
/// How much of the accent lies behind the name it is about.
const MARKED: f32 = 0.28;

/// One place in the list of a [`PeekView`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeekPlace {
    /// Its line of code, or its name.
    pub code: String,
    /// The bytes of `code` that name what is looked for.
    pub marked: Range<usize>,
    /// Where it is, at the right.
    pub says: String,
    /// How far in it stands, for a tree.
    pub depth: usize,
    /// Whether it opens to others, and whether it is open.
    pub opens: Option<bool>,
}

/// Places of one kind, such as the references, under a name that folds them away.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeekPart {
    pub name: String,
    /// How many there are, at the right of the name.
    pub says: String,
    pub places: Vec<PeekPlace>,
    pub is_folded: bool,
}

impl PeekPart {
    pub fn new(name: impl Into<String>, places: Vec<PeekPlace>) -> Self {
        Self {
            name: name.into(),
            says: places.len().to_string(),
            places,
            is_folded: false,
        }
    }
}

/// What somebody wants of a place, by the number of its part and its own number there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeekAnswer {
    /// Its code is to be shown.
    Shows(usize, usize),
    /// The editor is to go there.
    Goes(usize, usize),
    /// The places below it are to come, or to go away.
    Opens(usize, usize, bool),
}

pub struct PeekView {
    title: String,
    place: String,
    says: String,
    code: CodeEditor,
    parts: Vec<PeekPart>,
    list: LineList,
    /// The part and the place of each line of the list. The name of a part has no place.
    rows: Vec<(usize, Option<usize>)>,
    in_code: bool,
    /// The code holds the pointer.
    holds: bool,
    over_cross: bool,
    closes: bool,
    pressed: Option<(f64, usize)>,
    answers: Vec<PeekAnswer>,
}

impl PeekView {
    /// How high the line above the code is.
    pub const HEAD: f32 = height::STRIP;

    /// `title` says what is shown.
    pub fn new(title: impl Into<String>, mut code: CodeEditor) -> Self {
        code.room.nested = true;
        Self {
            title: title.into(),
            place: String::new(),
            says: String::new(),
            code,
            parts: Vec::new(),
            list: LineList::new(""),
            rows: Vec::new(),
            in_code: true,
            holds: false,
            over_cross: false,
            closes: false,
            pressed: None,
            answers: Vec::new(),
        }
    }

    /// Where the code is, beside the title.
    #[must_use]
    pub fn with_place(mut self, place: impl Into<String>) -> Self {
        self.place = place.into();
        self
    }

    /// What there is in all, at the right.
    #[must_use]
    pub fn with_says(mut self, says: impl Into<String>) -> Self {
        self.says = says.into();
        self
    }

    pub fn set_place(&mut self, place: impl Into<String>) {
        self.place = place.into();
    }

    pub fn set_says(&mut self, says: impl Into<String>) {
        self.says = says.into();
    }

    pub fn code(&self) -> &CodeEditor {
        &self.code
    }

    pub fn code_mut(&mut self) -> &mut CodeEditor {
        &mut self.code
    }

    /// Shows other code, such as that of a place in another file.
    pub fn set_code(&mut self, mut code: CodeEditor) {
        code.room.nested = true;
        self.holds = false;
        self.code = code;
    }

    /// Brings a line of the code into sight, with the name in it marked in the accent of `theme`.
    pub fn show(&mut self, line: usize, name: Range<usize>, theme: &Theme) {
        let high = self.code.effective_line_height(&Font::mono());
        self.code
            .document_mut()
            .move_to(TextPosition::new(line, name.start), false);
        self.code
            .set_scroll_pixels(line.saturating_sub(BEFORE) as f32 * high);
        self.code.set_range_highlights(vec![RangeHighlight {
            line,
            column: name.start,
            length: name.len(),
            color: theme.accent.with_alpha(MARKED),
        }]);
        self.code.reveal_caret();
    }

    /// The places to choose from. The first time there are some, the list takes the keyboard.
    pub fn set_parts(&mut self, parts: Vec<PeekPart>) {
        let chosen = self.chosen();
        if self.rows.is_empty() && parts.iter().any(|part| !part.places.is_empty()) {
            self.in_code = false;
        }
        self.parts = parts;
        self.lay_rows();
        if let Some((part, place)) = chosen {
            self.choose(part, place);
        }
    }

    pub fn parts(&self) -> &[PeekPart] {
        &self.parts
    }

    fn lay_rows(&mut self) {
        let mut lines = Vec::new();
        self.rows.clear();
        for (at, part) in self.parts.iter().enumerate() {
            self.rows.push((at, None));
            lines.push(ListLine {
                name: part.name.clone(),
                says: vec![(part.says.clone(), Tone::Neutral)],
                opens: Some(!part.is_folded),
                is_head: true,
                ..ListLine::default()
            });
            if part.is_folded {
                continue;
            }
            for (number, place) in part.places.iter().enumerate() {
                self.rows.push((at, Some(number)));
                lines.push(ListLine {
                    name: place.code.clone(),
                    says: vec![(place.says.clone(), Tone::Neutral)],
                    depth: place.depth + 1,
                    opens: place.opens,
                    is_code: true,
                    marked: place.marked.clone(),
                    ..ListLine::default()
                });
            }
        }
        self.list.set_lines(lines);
    }

    /// The part and the place that is chosen in the list.
    pub fn chosen(&self) -> Option<(usize, usize)> {
        let &(part, place) = self.rows.get(self.list.chosen()?)?;
        Some((part, place?))
    }

    /// Chooses a place in the list, without an answer to that.
    pub fn choose(&mut self, part: usize, place: usize) {
        let at = self.rows.iter().position(|row| *row == (part, Some(place)));
        self.list.choose(at);
    }

    /// Whether the keyboard is in the code, and not in the list.
    pub const fn is_in_code(&self) -> bool {
        self.in_code
    }

    pub fn has_answers(&self) -> bool {
        !self.answers.is_empty()
    }

    /// What was wanted since this was asked last.
    pub fn take_answers(&mut self) -> Vec<PeekAnswer> {
        std::mem::take(&mut self.answers)
    }

    /// Whether the cross was pressed. Taken once.
    pub(super) fn take_closes(&mut self) -> bool {
        std::mem::take(&mut self.closes)
    }

    /// The line at the top, the code and the list.
    fn areas(&self, bounds: Rect) -> (Rect, Rect, Rect) {
        let top = bounds.y + line::THIN;
        let head = Rect::new(bounds.x, top, bounds.width, Self::HEAD);
        let high = (bounds.bottom() - line::THIN - head.bottom()).max(0.0);
        let wide = if self.parts.is_empty() {
            0.0
        } else {
            (bounds.width * LIST)
                .clamp(LIST_WIDTH[0], LIST_WIDTH[1])
                .min(bounds.width)
                .round()
        };
        let code = Rect::new(bounds.x, head.bottom(), bounds.width - wide, high);
        (head, code, Rect::new(code.right(), code.y, wide, high))
    }

    fn cross(head: Rect) -> Rect {
        let side = height::CHIP;
        Rect::new(
            head.right() - space::INNER - side,
            head.center().y - side * 0.5,
            side,
            side,
        )
    }

    fn event_of_code(&mut self, ctx: &mut EventCtx, area: Rect, event: &Event) -> bool {
        let mut child = ctx.nested(area);
        child.focused = ctx.focused && self.in_code;
        self.code.event(&mut child, event);
        if let Some(holds) = child.capture_request() {
            self.holds = holds;
        }
        ctx.absorb(child)
    }

    fn event_of_list(&mut self, ctx: &mut EventCtx, area: Rect, event: &Event) -> bool {
        let before = self.list.chosen();
        let mut child = ctx.nested(area);
        child.focused = ctx.focused && !self.in_code;
        self.list.event(&mut child, event);
        let actions = child.take_actions();
        let taken = ctx.absorb(child);
        let is_press = matches!(event.event, InputEvent::Pointer(_));
        let mut answered = false;
        for action in actions {
            match action {
                Action::Selected(at) => {
                    answered = true;
                    let twice =
                        |(when, last): (f64, usize)| last == at && event.time - when < DOUBLE;
                    let goes = !is_press || self.pressed.take().is_some_and(twice);
                    let Some(&(part, Some(place))) = self.rows.get(at) else {
                        continue;
                    };
                    if goes {
                        self.answers.push(PeekAnswer::Goes(part, place));
                    } else {
                        self.pressed = Some((event.time, at));
                        self.answers.push(PeekAnswer::Shows(part, place));
                    }
                }
                Action::Command(at) => {
                    answered = true;
                    match self.rows.get(at as usize) {
                        Some(&(part, None)) => {
                            self.parts[part].is_folded ^= true;
                            self.lay_rows();
                        }
                        Some(&(part, Some(place))) => {
                            let is_open = self.parts[part].places[place].opens == Some(true);
                            self.answers.push(PeekAnswer::Opens(part, place, !is_open));
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
        if !answered
            && self.list.chosen() != before
            && let Some((part, place)) = self.chosen()
        {
            self.answers.push(PeekAnswer::Shows(part, place));
        }
        taken
    }
}

impl Widget for PeekView {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.code.theme_changed(theme);
        self.list.theme_changed(theme);
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.code.scale_changed(ui_scale, display_scale);
        self.list.scale_changed(ui_scale, display_scale);
    }

    fn accepts_text(&self) -> bool {
        self.in_code && self.code.accepts_text()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn wants_tab(&self) -> bool {
        !self.rows.is_empty() || self.code.wants_tab()
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let (head, code, list) = self.areas(bounds);
        if self.holds || code.contains(point) {
            return self.code.cursor(code, point);
        }
        if head.contains(point) {
            return Self::cross(head).contains(point).then_some(Cursor::Pointer);
        }
        self.list.cursor(list, point)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let (head, code, _) = self.areas(bounds);
        if code.contains(point) {
            return self.code.tooltip_at(code, point);
        }
        Self::cross(head)
            .contains(point)
            .then(|| "Close (Escape)".to_owned())
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<crate::ContextMenuEntry> {
        let (_, code, _) = self.areas(bounds);
        if code.contains(point) {
            self.code.context_menu_at(code, point)
        } else {
            Vec::new()
        }
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        let (_, code, _) = self.areas(ctx.bounds);
        ctx.forward(code, |child| self.code.on_context_menu_action(id, child))
            .0
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let (_, code, list) = self.areas(ctx.bounds);
        let mut child = ctx.nested(code);
        child.focused = ctx.focused && self.in_code;
        self.code.tick(&mut child, dt);
        ctx.absorb(child);
        if !self.rows.is_empty() {
            self.list.set_code_font(ctx.font.clone());
            ctx.forward(list, |child| self.list.tick(child, dt));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let (head, code, list) = self.areas(ctx.bounds);
        let has_list = !self.rows.is_empty();
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let at = pointer.position;
                if self.holds && pointer.phase != Phase::Down {
                    self.event_of_code(ctx, code, event);
                    if pointer.phase == Phase::Cancel {
                        self.holds = false;
                    }
                    return;
                }
                if pointer.phase == Phase::Down && (code.contains(at) || list.contains(at)) {
                    self.in_code = code.contains(at);
                    ctx.redraw();
                }
                if code.contains(at) {
                    self.event_of_code(ctx, code, event);
                } else if list.contains(at) {
                    self.event_of_list(ctx, list, event);
                } else if pointer.phase == Phase::Up
                    && pointer.button == MouseButton::Left
                    && Self::cross(head).contains(at)
                {
                    self.closes = true;
                    ctx.consume();
                }
            }
            InputEvent::MouseMotion(point) => {
                let over = Self::cross(head).contains(*point);
                if over != self.over_cross {
                    self.over_cross = over;
                    ctx.redraw();
                }
                if self.holds || code.contains(*point) {
                    self.event_of_code(ctx, code, event);
                }
                if has_list {
                    self.event_of_list(ctx, list, event);
                }
            }
            InputEvent::Scroll(_) if list.contains(event.mouse) => {
                self.event_of_list(ctx, list, event);
                // At its end the list keeps the wheel, or the code around the room would run away under it.
                ctx.consume();
            }
            InputEvent::Scroll(_) if code.contains(event.mouse) => {
                self.event_of_code(ctx, code, event);
            }
            InputEvent::Focus(false) if self.holds => {
                self.event_of_code(ctx, code, event);
                self.holds = false;
            }
            InputEvent::Key {
                key: Key::Tab,
                down: true,
                ..
            } if has_list && !(self.in_code && self.code.wants_tab()) => {
                self.in_code = !self.in_code;
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key { .. } if has_list && !self.in_code => {
                self.event_of_list(ctx, list, event);
            }
            InputEvent::Key { .. }
            | InputEvent::Text(_)
            | InputEvent::Paste(_)
            | InputEvent::Composition { .. }
                if self.in_code =>
            {
                self.event_of_code(ctx, code, event);
            }
            _ => {}
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (head, code, list) = self.areas(ctx.bounds);
        // The room hands on the font of the code around it.
        let (ui, t) = (Font::ui(), ctx.theme);
        ctx.canvas.fill_rect(head, t.panel());
        ctx.canvas.fill_rect(list, t.panel());
        let cross = Self::cross(head);
        parts::button(
            ctx.canvas,
            &ui,
            t,
            cross,
            Face::icon(Icon::CLOSE),
            Variant::Ghost,
            State::over(self.over_cross && ctx.hovered),
        );
        let from = head.x + space::EDGE;
        let mut room = Rect::new(
            from,
            head.y,
            (cross.x - space::EDGE - from).max(0.0),
            head.height,
        );
        let says = ui.measure(&self.says, text::SIDE).x;
        if !self.says.is_empty() && says <= room.width * 0.5 {
            let to = parts::word_at_end(ctx.canvas, &ui, room, &self.says, text::SIDE, t.quiet());
            room.width = (to - space::EDGE - from).max(0.0);
        }
        let end = parts::word(
            ctx.canvas,
            parts::bold(),
            room,
            &self.title,
            text::NAME,
            t.ink(),
        );
        let from = end + space::GAP;
        let rest = Rect::new(from, room.y, (room.right() - from).max(0.0), room.height);
        parts::word(ctx.canvas, &ui, rest, &self.place, text::SIDE, t.quiet());

        let (viewport, scale) = (ctx.viewport, ctx.scale);
        let (focused, hovered, pressed, enabled) =
            (ctx.focused, ctx.hovered, ctx.pressed, ctx.enabled);
        let code_font = ctx.font;
        let mut paint = |child: &dyn Widget, font: &Font, bounds: Rect, focused: bool| {
            ctx.canvas.clipped(bounds, |canvas| {
                child.paint(&mut Paint {
                    canvas,
                    font,
                    theme: t,
                    bounds,
                    viewport,
                    scale,
                    focused,
                    hovered,
                    pressed,
                    enabled,
                });
            });
        };
        paint(&self.code, code_font, code, focused && self.in_code);
        if !self.rows.is_empty() {
            paint(&self.list, &ui, list, focused && !self.in_code);
        }
        parts::rule(
            ctx.canvas,
            t,
            head.x,
            head.bottom() - line::THIN,
            head.width,
        );
        if !self.rows.is_empty() {
            let edge = Rect::new(list.x, list.y, line::THIN, list.height);
            ctx.canvas.fill_rect(edge, t.line());
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec2;
    use horizon_core::Rect;
    use horizon_graphics::Font;
    use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase, Pointer};

    use super::*;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 1000.0, 700.0);

    struct Shown {
        editor: CodeEditor,
        time: f64,
    }

    impl Shown {
        fn new() -> Self {
            let mut editor = CodeEditor::new("a row of the code\n".repeat(60));
            let place = |code: &str, says: &str| PeekPlace {
                code: code.to_owned(),
                says: says.to_owned(),
                ..PeekPlace::default()
            };
            let mut peek = PeekView::new("take_turn", CodeEditor::new("func take_turn() {}\n"));
            peek.set_parts(vec![
                PeekPart::new("Definition", vec![place("func take_turn()", "line 94")]),
                PeekPart::new(
                    "References",
                    vec![
                        place("this.take_turn();", "line 103"),
                        place("take_turn();", "line 44"),
                    ],
                ),
            ]);
            peek.choose(0, 0);
            assert!(editor.open_room(3, 240.0, peek));
            let mut shown = Self { editor, time: 1.0 };
            shown.tick();
            shown
        }

        fn tick(&mut self) {
            let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, false, false, true, Font::mono());
            self.editor.tick(&mut ctx, 0.016);
        }

        fn send(&mut self, event: InputEvent, mouse: Vec2) {
            let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, true, false, true, Font::mono());
            let event = Event {
                time: self.time,
                event,
                modifiers: Modifiers::default(),
                mouse,
            };
            self.editor.event(&mut ctx, &event);
        }

        fn key(&mut self, key: Key) {
            self.send(InputEvent::key(key, true), Vec2::ZERO);
        }

        fn press(&mut self, at: Vec2) {
            for phase in [Phase::Down, Phase::Up] {
                self.send(
                    InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
                    at,
                );
            }
            self.time += 0.1;
        }

        fn areas(&mut self) -> (Rect, Rect, Rect) {
            let full = self
                .editor
                .room_bounds(BOUNDS, &Font::mono())
                .expect("a room");
            self.peek().areas(full)
        }

        fn peek(&mut self) -> &mut PeekView {
            self.editor.room_content_mut().expect("the peek")
        }

        fn answers(&mut self) -> Vec<PeekAnswer> {
            self.peek().take_answers()
        }
    }

    #[test]
    fn the_keys_choose_a_place_and_enter_goes_there() {
        let mut shown = Shown::new();
        // The name of the next part stands between the two.
        shown.key(Key::Down);
        assert_eq!(shown.answers(), []);
        shown.key(Key::Down);
        assert_eq!(shown.answers(), [PeekAnswer::Shows(1, 0)]);
        shown.key(Key::Enter);
        assert_eq!(shown.answers(), [PeekAnswer::Goes(1, 0)]);
        shown.send(InputEvent::Text("x".into()), Vec2::ZERO);
        assert_eq!(
            shown.peek().code().document().text(),
            "func take_turn() {}\n",
            "the list has the keyboard"
        );
    }

    #[test]
    fn a_press_shows_a_place_and_two_go_there() {
        let mut shown = Shown::new();
        let (.., list) = shown.areas();
        let high = Theme::default().rows().list;
        // The name of the first part, its place, the name of the second one, then its first place.
        let at = Vec2::new(list.center().x, list.y + high * 3.5);
        shown.press(at);
        assert_eq!(shown.answers(), [PeekAnswer::Shows(1, 0)]);
        shown.press(at);
        assert_eq!(shown.answers(), [PeekAnswer::Goes(1, 0)]);
        // Folded away, the second part has no lines, and the choice of the first one holds.
        shown.press(Vec2::new(at.x, list.y + high * 2.5));
        assert_eq!(shown.peek().rows.len(), 3);
        assert_eq!(shown.answers(), []);
    }

    #[test]
    fn the_code_takes_the_keyboard_with_a_press_or_tab() {
        let mut shown = Shown::new();
        shown.key(Key::Tab);
        assert!(shown.peek().is_in_code());
        shown.send(InputEvent::Text("x".into()), Vec2::ZERO);
        assert_eq!(
            shown.peek().code().document().text(),
            "xfunc take_turn() {}\n"
        );
        assert!(
            shown.editor.document().text().starts_with("a row"),
            "the code around it stays"
        );
        let mut shown = Shown::new();
        let (_, code, _) = shown.areas();
        shown.press(code.center());
        assert!(shown.peek().is_in_code());
        shown.key(Key::Escape);
        assert!(!shown.editor.room_is_open());
    }

    #[test]
    fn the_cross_and_escape_close_it() {
        for with_cross in [true, false] {
            let mut shown = Shown::new();
            let (head, ..) = shown.areas();
            if with_cross {
                shown.press(PeekView::cross(head).center());
            } else {
                shown.key(Key::Escape);
            }
            assert!(!shown.editor.room_is_open());
            assert!(shown.editor.take_room_closed());
        }
    }
}
