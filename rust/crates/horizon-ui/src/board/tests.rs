use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton, Scroll};

use super::draw::step_of;
use super::*;
use crate::accessibility::Role;
use crate::{Action, Cursor, Ui, Widget, WidgetId};

/// The board is as large as its units within the rulers, with the room around it that it leaves by itself.
const BOUNDS: Rect = Rect::new(0.0, 0.0, 400.0 + RULER + AROUND * 2.0, 300.0 + RULER + AROUND * 2.0);

struct Shown {
    ui: Ui,
    id: WidgetId,
    link: BoardLink,
    input: InputState,
    time: f64,
}

fn part(id: &str, area: [f32; 4], within: Option<&str>) -> BoardPart {
    let [x, y, width, height] = area;
    BoardPart {
        id: id.into(),
        area: Rect::new(x, y, width, height),
        within: within.map(str::to_owned),
        kind: "stack".into(),
        ..BoardPart::default()
    }
}

/// A panel with two buttons in it, and a picture beside the panel.
fn page() -> BoardPage {
    BoardPage {
        id: "menu.layout.hor".into(),
        size: Vec2::new(400.0, 300.0),
        parts: vec![
            part("panel", [20.0, 20.0, 200.0, 200.0], None),
            part("play", [40.0, 40.0, 100.0, 30.0], Some("panel")),
            part("quit", [40.0, 100.0, 100.0, 30.0], Some("panel")),
            part("logo", [300.0, 20.0, 60.0, 60.0], None),
        ],
        ..BoardPage::default()
    }
}

impl Shown {
    fn new(page: BoardPage) -> Self {
        let link = BoardLink::default();
        let mut board = Board::new(link.clone());
        board.show(page);
        let mut ui = Ui::new();
        let id = ui.add(board);
        ui.style_mut(id).expect("a style").fill = horizon_layout::Fill::Both;
        let mut shown = Self { ui, id, link, input: InputState::default(), time: 0.0 };
        shown.frame();
        shown.ui.draw(&mut Canvas::new(), 1.0);
        shown.ui.set_keyboard_focus(Some(id));
        shown.frame();
        shown
    }

    /// One frame, and what the board says in it.
    fn frame(&mut self) -> Vec<BoardEvent> {
        self.time += 1.0;
        self.quick()
    }

    fn push(&mut self, event: InputEvent) {
        self.input.push_at(self.time, event);
    }

    /// One right after the one before.
    fn quick(&mut self) -> Vec<BoardEvent> {
        self.ui.update(&self.input, BOUNDS, 0.01);
        self.input.end_frame();
        let said = self.link.take();
        let changed = self.ui.drain_actions().into_iter().filter(|(_, action)| *action == Action::Changed).count();
        assert_eq!(changed, said.len(), "each is told once");
        said
    }

    fn board(&mut self) -> &mut Board {
        self.ui.get_mut::<Board>(self.id).expect("the board")
    }

    /// A point of the board on the screen.
    fn at(&self, x: f32, y: f32) -> Vec2 {
        let sight = self.ui.get::<Board>(self.id).expect("the board").sight(BOUNDS);
        sight.point(Vec2::new(x, y))
    }

    fn button(&mut self, button: MouseButton, down: bool, x: f32, y: f32) -> Vec<BoardEvent> {
        let at = self.at(x, y);
        self.push(InputEvent::moved(at));
        self.push(InputEvent::mouse(button, down, at));
        self.frame()
    }

    fn press(&mut self, x: f32, y: f32) -> Vec<BoardEvent> {
        let mut said = self.button(MouseButton::Left, true, x, y);
        said.extend(self.button(MouseButton::Left, false, x, y));
        said
    }

    fn moves(&mut self, x: f32, y: f32) -> Vec<BoardEvent> {
        let at = self.at(x, y);
        self.push(InputEvent::moved(at));
        self.frame()
    }

    fn drags(&mut self, from: [f32; 2], to: [f32; 2]) -> Vec<BoardEvent> {
        let mut said = self.button(MouseButton::Left, true, from[0], from[1]);
        said.extend(self.moves((from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5));
        said.extend(self.moves(to[0], to[1]));
        said.extend(self.button(MouseButton::Left, false, to[0], to[1]));
        said
    }

    fn holds(&mut self, modifiers: Modifiers) {
        self.push(InputEvent::Modifiers(modifiers));
        self.frame();
    }

    fn key(&mut self, key: Key) -> Vec<BoardEvent> {
        self.push(InputEvent::key(key, true));
        self.push(InputEvent::key(key, false));
        self.frame()
    }
}

fn chose(ids: &[&str]) -> BoardEvent {
    BoardEvent::Chose(ids.iter().map(|id| (*id).to_owned()).collect())
}

fn moved(ids: &[&str], x: f32, y: f32) -> BoardEvent {
    let ids = ids.iter().map(|id| (*id).to_owned()).collect();
    BoardEvent::Moved { ids, by: Vec2::new(x, y) }
}

const NOTHING: [BoardEvent; 0] = [];

const SHIFT: Modifiers = Modifiers { shift: true, control: false, alt: false, super_key: false };
const ALT: Modifiers = Modifiers { alt: true, shift: false, control: false, super_key: false };
/// Command on macOS.
const CONTROL: Modifiers = Modifiers { control: !crate::display::PRIMARY_IS_COMMAND, shift: false, alt: false, super_key: crate::display::PRIMARY_IS_COMMAND };
const NONE: Modifiers = Modifiers { control: false, shift: false, alt: false, super_key: false };

#[test]
fn a_press_chooses_the_part_in_front() {
    let mut shown = Shown::new(page());
    assert_eq!(shown.press(50.0, 50.0), [chose(&["play"])]);
    assert_eq!(shown.press(200.0, 200.0), [chose(&["panel"])]);
    assert_eq!(shown.press(250.0, 250.0), [chose(&[])], "beside all of them");
    assert_eq!(shown.press(250.0, 250.0), NOTHING, "nothing changed");
}

#[test]
fn shift_and_control_choose_several() {
    let mut shown = Shown::new(page());
    shown.press(50.0, 50.0);
    shown.holds(SHIFT);
    assert_eq!(shown.press(50.0, 110.0), [chose(&["play", "quit"])]);
    shown.holds(CONTROL);
    assert_eq!(shown.press(50.0, 50.0), [chose(&["quit"])]);
}

#[test]
fn a_locked_and_a_hidden_part_let_the_pointer_through() {
    let mut open = page();
    open.parts[1].is_locked = true;
    let mut shown = Shown::new(open);
    assert_eq!(shown.press(50.0, 50.0), [chose(&["panel"])]);
    let mut open = page();
    open.parts[0].is_hidden = true;
    let mut shown = Shown::new(open);
    assert_eq!(shown.press(50.0, 50.0), NOTHING, "what is in a hidden one is hidden too");
}

#[test]
fn a_drag_says_how_far_once() {
    let mut shown = Shown::new(page());
    assert_eq!(shown.drags([310.0, 30.0], [290.0, 65.0]), [chose(&["logo"]), moved(&["logo"], -20.0, 35.0)]);
}

#[test]
fn all_the_chosen_ones_go_together() {
    let mut shown = Shown::new(page());
    shown.press(50.0, 50.0);
    shown.holds(SHIFT);
    shown.press(50.0, 110.0);
    shown.press(310.0, 30.0);
    shown.holds(NONE);
    let said = shown.drags([50.0, 50.0], [57.0, 61.0]);
    assert_eq!(said, [moved(&["play", "quit", "logo"], 7.0, 11.0)], "the press on one of them doesn't drop the others");
    assert_eq!(shown.press(50.0, 50.0), [chose(&["play"])], "without a drag it means this one alone");
}

#[test]
fn what_is_in_a_chosen_part_goes_along_and_isnt_named() {
    let mut open = page();
    open.chosen = vec!["play".into(), "panel".into()];
    let mut shown = Shown::new(open);
    assert_eq!(shown.drags([200.0, 200.0], [210.0, 200.0]), [moved(&["panel"], 10.0, 0.0)]);
}

#[test]
fn an_edge_changes_the_size() {
    let mut open = page();
    open.chosen = vec!["logo".into()];
    let mut shown = Shown::new(open);
    let said = shown.drags([360.0, 50.0], [380.0, 90.0]);
    let area = Rect::new(300.0, 20.0, 80.0, 60.0);
    assert_eq!(said, [BoardEvent::Sized { id: "logo".into(), area }]);
}

#[test]
fn escape_takes_a_drag_back_and_then_the_choice() {
    let mut shown = Shown::new(page());
    shown.button(MouseButton::Left, true, 310.0, 30.0);
    shown.moves(280.0, 60.0);
    assert_eq!(shown.key(Key::Escape), NOTHING);
    assert_eq!(shown.button(MouseButton::Left, false, 280.0, 60.0), NOTHING, "it stays where it was");
    assert_eq!(shown.key(Key::Escape), [chose(&[])]);
}

#[test]
fn a_part_that_stays_says_why_and_only_when_somebody_tries() {
    let mut open = page();
    open.parts[1].stays = "The stack places it.".into();
    let mut shown = Shown::new(open);
    assert_eq!(shown.press(50.0, 50.0), [chose(&["play"])]);
    let why = BoardEvent::Refused("The stack places it.".into());
    assert_eq!(shown.drags([50.0, 50.0], [90.0, 50.0]), [why.clone()]);
    assert_eq!(shown.key(Key::Left), [why]);
}

#[test]
fn nothing_changes_while_the_page_rests() {
    let mut open = page();
    open.rests = "Line 14 has an error.".into();
    open.chosen = vec!["logo".into()];
    let mut shown = Shown::new(open);
    let why = BoardEvent::Refused("Line 14 has an error.".into());
    assert_eq!(shown.drags([310.0, 30.0], [340.0, 30.0]), [why.clone()]);
    assert_eq!(shown.drags([360.0, 50.0], [380.0, 50.0]), [why.clone()]);
    assert_eq!(shown.key(Key::Up), [why]);
}

#[test]
fn lines_hold_a_part_and_control_lets_go_of_them() {
    let mut open = page();
    open.snaps = true;
    let mut shown = Shown::new(open);
    // Its middle comes to two units from the middle of the board.
    let said = shown.drags([310.0, 30.0], [182.0, 30.0]);
    assert_eq!(said[1], moved(&["logo"], -130.0, 0.0));
    shown.button(MouseButton::Left, true, 330.0, 50.0);
    shown.moves(300.0, 50.0);
    shown.holds(CONTROL);
    shown.moves(202.0, 50.0);
    assert_eq!(shown.button(MouseButton::Left, false, 202.0, 50.0), [moved(&["logo"], -128.0, 0.0)]);
}

#[test]
fn a_part_goes_in_steps_of_the_grid() {
    let mut open = page();
    open.grid = Some(8.0);
    let mut shown = Shown::new(open);
    assert_eq!(shown.drags([310.0, 30.0], [321.0, 33.0])[1], moved(&["logo"], 8.0, 0.0));
}

#[test]
fn a_rectangle_chooses_what_it_goes_over() {
    let mut shown = Shown::new(page());
    assert_eq!(shown.drags([260.0, 5.0], [380.0, 100.0]), [chose(&["logo"])]);
    let mut open = page();
    open.parts[0].is_locked = true;
    let mut shown = Shown::new(open);
    assert_eq!(shown.drags([30.0, 30.0], [100.0, 120.0]), [chose(&["play", "quit"])]);
}

#[test]
fn enter_and_a_double_click_open_a_part() {
    let mut shown = Shown::new(page());
    shown.press(310.0, 30.0);
    let opened = BoardEvent::Opened("logo".into());
    assert_eq!(shown.key(Key::Enter), [opened.clone()]);
    let at = shown.at(310.0, 30.0);
    let mut said = Vec::new();
    for down in [true, false, true, false] {
        shown.push(InputEvent::mouse(MouseButton::Left, down, at));
        said.extend(shown.quick());
    }
    assert_eq!(said, [opened]);
}

#[test]
fn the_arrows_move_what_is_chosen() {
    let mut open = page();
    open.chosen = vec!["play".into(), "logo".into()];
    let mut shown = Shown::new(open);
    assert_eq!(shown.key(Key::Right), [moved(&["play", "logo"], 1.0, 0.0)]);
    shown.holds(SHIFT);
    assert_eq!(shown.key(Key::Up), [moved(&["play", "logo"], 0.0, -10.0)]);
}

#[test]
fn a_right_click_is_about_what_is_under_it() {
    let mut open = page();
    open.chosen = vec!["play".into(), "quit".into()];
    let mut shown = Shown::new(open);
    assert_eq!(shown.button(MouseButton::Right, true, 50.0, 110.0), NOTHING, "all that is chosen");
    shown.button(MouseButton::Right, false, 50.0, 110.0);
    assert_eq!(shown.button(MouseButton::Right, true, 310.0, 30.0), [chose(&["logo"])]);
}

#[test]
fn it_begins_with_all_of_it_in_sight() {
    let mut shown = Shown::new(page());
    assert_eq!(shown.board().sight(BOUNDS).zoom, 1.0);
    let half = Rect::new(0.0, 0.0, 200.0 + RULER + AROUND * 2.0, 900.0);
    assert_eq!(shown.board().sight(half).zoom, 0.5);
}

#[test]
fn control_and_the_wheel_change_the_size_around_the_pointer() {
    let mut shown = Shown::new(page());
    let at = shown.at(310.0, 30.0);
    shown.push(InputEvent::moved(at));
    shown.holds(CONTROL);
    shown.push(InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 2.0))));
    shown.frame();
    let sight = shown.board().sight(BOUNDS);
    assert!(sight.zoom > 1.0);
    assert!(sight.place(at).distance(Vec2::new(310.0, 30.0)) < 1.0, "it stays under the pointer");
    shown.holds(NONE);
    shown.push(InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 1.0))));
    shown.frame();
    assert_eq!(shown.board().sight(BOUNDS).zoom, sight.zoom, "the wheel alone only moves it");
    assert!(shown.board().sight(BOUNDS).origin.y > sight.origin.y);
}

#[test]
fn a_program_and_the_buttons_change_the_size_too() {
    let mut shown = Shown::new(page());
    shown.link.zoom_in();
    shown.board().show(page());
    assert_eq!(shown.board().sight(BOUNDS).zoom, STEP);
    shown.link.fit();
    shown.board().show(page());
    assert_eq!(shown.board().sight(BOUNDS).zoom, 1.0);

    let plate = shown.board().zoom_area(BOUNDS, &Font::ui()).expect("the buttons");
    let first = plate.min() + Vec2::splat(15.0);
    for down in [true, false] {
        shown.push(InputEvent::moved(first));
        shown.push(InputEvent::mouse(MouseButton::Left, down, first));
        assert_eq!(shown.frame(), NOTHING, "a press on them is none on the board");
    }
    assert_eq!(shown.board().sight(BOUNDS).zoom, 1.0 / STEP);
}

#[test]
fn a_zoom_that_comes_before_the_first_frame_waits_for_it() {
    let link = BoardLink::default();
    let mut board = Board::new(link.clone());
    link.zoom_in();
    board.show(page());
    assert_eq!(link.look().zoom, None);
    board.bounds.set(BOUNDS);
    board.show(page());
    assert_eq!(link.look().zoom, Some(STEP));
}

#[test]
fn another_page_begins_with_all_of_it_and_the_same_one_doesnt() {
    let mut shown = Shown::new(page());
    shown.link.zoom_in();
    shown.board().show(page());
    shown.board().show(page());
    assert_eq!(shown.board().sight(BOUNDS).zoom, STEP);
    shown.board().show(BoardPage { id: "hud.layout.hor".into(), ..page() });
    assert_eq!(shown.board().sight(BOUNDS).zoom, 1.0);
}

#[test]
fn a_program_shows_it_as_somebody_left_it() {
    let link = BoardLink::default();
    let mut board = Board::new(link.clone());
    let look = BoardLook { zoom: Some(2.0), pan: Vec2::new(30.0, -8.0) };
    link.look_as(look);
    board.show(page());
    assert_eq!((link.look(), board.exact_sight(BOUNDS).zoom), (look, 2.0), "the first page doesn't take it back");
    link.look_as(BoardLook { zoom: Some(f32::NAN), pan: Vec2::INFINITY });
    board.show(page());
    assert_eq!(link.look(), BoardLook::default(), "what a file says may be anything");

    let mut shown = Shown::new(page());
    shown.link.zoom_in();
    shown.board().show(page());
    assert_eq!(shown.link.look().zoom, Some(STEP));
    let before = shown.link.look().pan;
    shown.push(InputEvent::moved(shown.at(200.0, 150.0)));
    shown.push(InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, 1.0))));
    shown.frame();
    assert!(shown.link.look().pan.y > before.y, "also what the wheel did");
}

#[test]
fn the_pointer_says_what_an_edge_does() {
    let mut open = page();
    open.chosen = vec!["logo".into()];
    let mut shown = Shown::new(open);
    let points = [[360.0, 50.0], [360.0, 80.0], [330.0, 20.0], [330.0, 50.0]].map(|[x, y]| shown.at(x, y));
    let cursors = points.map(|point| shown.board().cursor(BOUNDS, point));
    let sizes = [Cursor::ResizeHorizontal, Cursor::ResizeNwSe, Cursor::ResizeVertical];
    assert_eq!(cursors[..3], sizes.map(Some));
    assert_eq!(cursors[3], None);
}

#[test]
fn the_numbers_of_a_ruler_keep_their_distance() {
    for (zoom, step) in [(0.275, 400.0), (0.4625, 200.0), (1.0, 100.0), (4.0, 20.0), (16.0, 4.0)] {
        assert_eq!(step_of(zoom), step, "at {zoom}");
    }
}

#[test]
fn it_reads_its_parts_out_and_draws_all_of_them() {
    let mut open = page();
    open.chosen = vec!["logo".into()];
    open.parts[3].text = "Dusk".into();
    for ground in [BoardGround::Dark, BoardGround::Light, BoardGround::Checker] {
        open.ground = ground;
        let mut shown = Shown::new(open.clone());
        shown.holds(ALT);
        let mut canvas = horizon_graphics::Canvas::new();
        shown.ui.draw(&mut canvas, 1.0);
        assert!(!canvas.is_empty());
    }
    let mut shown = Shown::new(open);
    let node = shown.board().access_node(BOUNDS).expect("it says what it is");
    let logo = node.walk().find(|node| node.name == "logo").expect("the picture");
    assert_eq!((logo.role, &*logo.value, logo.is_selected), (Role::ListBoxOption, "Dusk", true));
}
