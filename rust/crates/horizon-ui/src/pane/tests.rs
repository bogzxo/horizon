use std::cell::Cell;
use std::rc::Rc;

use horizon_core::Color;
use horizon_input::{Modifiers, MouseButton, Scroll};

use super::*;
use crate::ContextMenuEntry;

const VIEW: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const LEFT: Rect = Rect::new(0.0, 0.0, 200.0, 600.0);
const RIGHT: Rect = Rect::new(600.0, 0.0, 200.0, 600.0);

/// What a control heard, to look at from outside.
#[derive(Default)]
struct Heard {
    drawn: Cell<u32>,
    presses: Cell<u32>,
    keys: Cell<u32>,
    turns: Cell<u32>,
    is_away: Cell<bool>,
    lost_keyboard: Cell<u32>,
    had_keyboard: Cell<bool>,
}

/// A control with a menu that reaches out of it.
struct Probe {
    heard: Rc<Heard>,
    is_open: bool,
    /// How many times Tab stays in it.
    stops: u32,
    at: u32,
    wakes: Option<f32>,
}

impl Probe {
    fn new(heard: &Rc<Heard>) -> Self {
        Self { heard: heard.clone(), is_open: false, stops: 1, at: 0, wakes: None }
    }
}

impl Widget for Probe {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(40.0, 20.0)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.heard.drawn.set(self.heard.drawn.get() + 1);
        self.heard.had_keyboard.set(ctx.focused);
        ctx.canvas.fill_rect(ctx.bounds, ctx.theme.panel());
        ctx.canvas.text(ctx.font, "pane", ctx.bounds.min() + Vec2::splat(8.0), 13.0, ctx.theme.text);
        if let Some(seconds) = self.wakes {
            ctx.redraw_after(seconds);
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn wants_tab(&self) -> bool {
        self.stops > 1
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn focus_entered(&mut self, _reverse: bool) {
        self.at = 0;
    }

    fn overlay_bounds(&self, bounds: Rect, _viewport: Rect) -> Option<Rect> {
        self.is_open.then(|| Rect::new(bounds.x + 100.0, 100.0, 300.0, 200.0))
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        ctx.canvas.fill_rect(Rect::new(ctx.bounds.x + 100.0, 100.0, 300.0, 200.0), Color::WHITE);
    }

    fn context_menu_at(&self, _bounds: Rect, _point: Vec2) -> Vec<ContextMenuEntry> {
        Vec::new()
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let heard = &self.heard;
        match &event.event {
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Down => {
                if self.is_open && !ctx.bounds.contains(pointer.position) {
                    self.is_open = false;
                    ctx.redraw();
                    return ctx.consume();
                }
                heard.presses.set(heard.presses.get() + 1);
                ctx.capture();
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Move => {
                heard.is_away.set(!ctx.bounds.contains(pointer.position));
            }
            InputEvent::Key { key: Key::Tab, down: true, .. } if self.at + 1 < self.stops => {
                self.at += 1;
                ctx.consume();
            }
            InputEvent::Key { key: Key::A, down: true, .. } => {
                heard.keys.set(heard.keys.get() + 1);
                ctx.consume();
            }
            InputEvent::Scroll(_) => {
                heard.turns.set(heard.turns.get() + 1);
                ctx.consume();
            }
            InputEvent::Focus(false) => heard.lost_keyboard.set(heard.lost_keyboard.get() + 1),
            _ => {}
        }
    }
}

struct Desk {
    left: UiPane<Probe>,
    right: UiPane<Probe>,
    panes: Panes,
    seen: [Rc<Heard>; 2],
    captured: bool,
}

impl Desk {
    fn new() -> Self {
        let seen = [Rc::new(Heard::default()), Rc::new(Heard::default())];
        let mut left = UiPane::new(Probe::new(&seen[0]));
        let mut right = UiPane::new(Probe::new(&seen[1]));
        left.place(LEFT);
        right.place(RIGHT);
        let mut desk = Self { left, right, panes: Panes::new(), seen, captured: false };
        desk.frame();
        desk
    }

    fn ctx(&self) -> EventCtx {
        EventCtx::new(VIEW, VIEW, true, true, self.captured, true, Font::ui())
    }

    fn send(&mut self, event: InputEvent, mouse: Vec2) -> (Option<usize>, EventCtx) {
        let mut ctx = self.ctx();
        let event = Event { time: 0.0, event, modifiers: Modifiers::default(), mouse };
        let had = self.panes.event(&mut ctx, &event, &mut [&mut *self.left, &mut *self.right]);
        if let Some(captured) = ctx.capture_request() {
            self.captured = captured;
        }
        (had, ctx)
    }

    fn press(&mut self, at: Vec2) -> Option<usize> {
        let (had, _) = self.send(InputEvent::mouse(MouseButton::Left, true, at), at);
        self.send(InputEvent::mouse(MouseButton::Left, false, at), at);
        had
    }

    fn go(&mut self, to: Vec2) -> Option<usize> {
        self.send(InputEvent::moved(to), to).0
    }

    fn key(&mut self, key: Key) -> Option<usize> {
        self.send(InputEvent::key(key, true), Vec2::ZERO).0
    }

    /// One frame of the host.
    fn frame(&mut self) -> Canvas {
        let mut ctx = self.ctx();
        self.panes.tick(&mut ctx, 0.016, &mut [&mut *self.left, &mut *self.right]);
        let mut canvas = Canvas::new();
        self.paint(&mut canvas);
        canvas
    }

    fn paint(&self, canvas: &mut Canvas) {
        let theme = Theme::dark();
        let font = Font::ui();
        let mut paint = Paint {
            canvas,
            font: &font,
            theme: &theme,
            bounds: VIEW,
            viewport: VIEW,
            scale: 1.0,
            focused: true,
            hovered: true,
            pressed: false,
            enabled: true,
        };
        self.panes.paint(&mut paint, &[&self.left, &self.right]);
    }

    fn drawn(&self) -> [u32; 2] {
        self.seen.each_ref().map(|heard| heard.drawn.get())
    }
}

#[test]
fn what_did_not_change_is_not_drawn_again() {
    let mut desk = Desk::new();
    desk.frame();
    let before = desk.drawn();
    // The pointer goes about between them.
    for step in 0..20 {
        desk.go(Vec2::new(300.0 + step as f32, 300.0));
        let canvas = desk.frame();
        assert!(!canvas.is_empty(), "both are still on show");
    }
    assert_eq!(desk.drawn(), before);
    // One of them changes, and only that one is drawn.
    desk.left.get_mut().at = 0;
    desk.frame();
    assert_eq!(desk.drawn(), [before[0] + 1, before[1]]);
}

#[test]
fn it_looks_the_same_drawn_and_shown_again() {
    let mut desk = Desk::new();
    desk.left.get_mut().at = 0;
    let drawn = desk.frame();
    let shown = desk.frame();
    assert_eq!(drawn.batch_count(), shown.batch_count());
    assert_eq!(format!("{drawn:?}"), format!("{shown:?}"));
}

#[test]
fn it_is_drawn_again_for_another_size_and_when_it_is_moved() {
    let mut desk = Desk::new();
    let before = desk.drawn();
    desk.left.place(Rect::new(0.0, 0.0, 240.0, 600.0));
    desk.frame();
    assert_eq!(desk.drawn(), [before[0] + 1, before[1]]);
    desk.left.place(Rect::new(10.0, 0.0, 240.0, 600.0));
    desk.frame();
    assert_eq!(desk.drawn(), [before[0] + 2, before[1]]);
    assert_eq!(desk.left.area(), Rect::new(10.0, 0.0, 240.0, 600.0));
}

#[test]
fn a_control_that_waits_is_drawn_when_the_time_has_come() {
    let mut desk = Desk::new();
    desk.left.get_mut().wakes = Some(0.3);
    desk.frame();
    let before = desk.drawn();
    desk.frame();
    assert_eq!(desk.drawn(), before, "not before it");
    std::thread::sleep(Duration::from_millis(330));
    desk.frame();
    assert_eq!(desk.drawn(), [before[0] + 1, before[1]]);
}

#[test]
fn a_press_gives_the_keyboard_to_its_pane_and_a_key_goes_there() {
    let mut desk = Desk::new();
    assert_eq!(desk.key(Key::A), None, "the host has it at first");
    assert_eq!(desk.press(Vec2::new(50.0, 50.0)), Some(0));
    assert_eq!(desk.panes.keyboard(), Some(0));
    assert_eq!(desk.key(Key::A), Some(0));
    assert_eq!(desk.key(Key::B), None, "nobody in it wants this one");
    assert_eq!(desk.press(Vec2::new(650.0, 50.0)), Some(1));
    assert_eq!(desk.seen[0].lost_keyboard.get(), 1, "it hears that it lost it");
    desk.key(Key::A);
    assert_eq!((desk.seen[0].keys.get(), desk.seen[1].keys.get()), (1, 1));
    desk.frame();
    assert_eq!((desk.seen[0].had_keyboard.get(), desk.seen[1].had_keyboard.get()), (false, true));
    // A press on what the host draws takes it back.
    assert_eq!(desk.press(Vec2::new(400.0, 50.0)), None);
    assert_eq!((desk.panes.keyboard(), desk.key(Key::A)), (None, None));
}

#[test]
fn tab_goes_through_a_pane_and_on_to_the_next_one() {
    let mut desk = Desk::new();
    desk.left.get_mut().stops = 3;
    desk.press(Vec2::new(50.0, 50.0));
    assert_eq!((desk.key(Key::Tab), desk.key(Key::Tab)), (Some(0), Some(0)));
    assert_eq!(desk.key(Key::Tab), Some(1));
    assert_eq!(desk.panes.keyboard(), Some(1));
    // And round to the first.
    assert_eq!(desk.key(Key::Tab), Some(0));
    desk.right.show(false);
    desk.left.get_mut().at = 2;
    assert_eq!(desk.key(Key::Tab), None, "there is no other one");
}

#[test]
fn a_press_beside_an_open_menu_closes_it_and_does_nothing_else() {
    let mut desk = Desk::new();
    desk.left.get_mut().is_open = true;
    desk.frame();
    // The menu reaches out of its pane, over what the host draws.
    assert_eq!(desk.go(Vec2::new(350.0, 150.0)), Some(0));
    assert_eq!(desk.press(Vec2::new(650.0, 50.0)), Some(0));
    assert!(!desk.left.get().is_open);
    assert_eq!(desk.seen[1].presses.get(), 0);
    assert_eq!(desk.go(Vec2::new(350.0, 150.0)), None);
    assert_eq!(desk.press(Vec2::new(650.0, 50.0)), Some(1));
}

#[test]
fn a_pane_with_the_pointer_keeps_it_until_it_is_let_go() {
    let mut desk = Desk::new();
    let start = Vec2::new(50.0, 50.0);
    let (_, ctx) = desk.send(InputEvent::mouse(MouseButton::Left, true, start), start);
    assert_eq!(ctx.capture_request(), Some(true));
    assert_eq!(desk.go(Vec2::new(650.0, 50.0)), Some(0));
    assert!(desk.seen[0].is_away.get(), "and hears where it went");
    let end = Vec2::new(650.0, 60.0);
    let (_, ctx) = desk.send(InputEvent::mouse(MouseButton::Left, false, end), end);
    assert_eq!(ctx.capture_request(), Some(false));
    assert_eq!(desk.go(end), Some(1));
}

#[test]
fn a_pane_hears_that_the_pointer_left_it() {
    let mut desk = Desk::new();
    desk.go(Vec2::new(50.0, 50.0));
    assert!(!desk.seen[0].is_away.get());
    assert_eq!(desk.panes.over(), Some(0));
    desk.go(Vec2::new(400.0, 50.0));
    assert!(desk.seen[0].is_away.get());
    assert_eq!(desk.panes.over(), None);
}

#[test]
fn the_wheel_turns_what_is_under_the_pointer() {
    let mut desk = Desk::new();
    desk.press(Vec2::new(50.0, 50.0));
    let turn = InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 1.0)));
    assert_eq!(desk.send(turn.clone(), Vec2::new(650.0, 50.0)).0, Some(1));
    assert_eq!(desk.send(turn, Vec2::new(400.0, 50.0)).0, None);
    assert_eq!((desk.seen[0].turns.get(), desk.seen[1].turns.get()), (0, 1));
}

#[test]
fn a_hidden_pane_has_no_keyboard_and_is_not_drawn() {
    let mut desk = Desk::new();
    desk.press(Vec2::new(50.0, 50.0));
    desk.left.show(false);
    let before = desk.drawn();
    desk.frame();
    assert_eq!((desk.panes.keyboard(), desk.drawn()), (None, before));
    assert_eq!(desk.go(Vec2::new(50.0, 50.0)), None);
    assert!(desk.left.access_nodes().is_empty());
}
