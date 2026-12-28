//! A view with a bar over its whole width, up to three columns below it, and lists that open over the rest where it is narrow.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, InputState, MouseButton, Phase};
use horizon_layout::{Fill, Style};
use horizon_ui::controls::Tool;
use horizon_ui::look::{height, line, space};
use horizon_ui::menus::MenuEntries;
use horizon_ui::theme::Tone;
use horizon_ui::view::{Asks, Parts, Said, Side, Spot, View, ViewModel};
use horizon_ui::{Action, EventCtx, Paint, Ui, Widget, WidgetId};

/// Where the pointer was over it last, and what was pressed on it.
#[derive(Default)]
struct Ground {
    over: Option<Vec2>,
}

impl Widget for Ground {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, _ctx: &mut Paint<'_>) {}

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let InputEvent::Pointer(pointer) = &event.event else {
            return;
        };
        self.over = Some(pointer.position).filter(|point| ctx.bounds.contains(*point));
        if pointer.phase == Phase::Down {
            ctx.emit(Action::Custom(format!("{:?}", pointer.button)));
        }
    }

    fn focusable(&self) -> bool {
        true
    }
}

#[derive(Default)]
struct Tools {
    is_narrow: bool,
    open: Option<Side>,
    /// The button that the canvas was pressed with last.
    pressed: String,
    said: Vec<(&'static str, Said)>,
    asks: Asks,
}

impl ViewModel for Tools {
    type Pick = String;

    fn build(&self, parts: &mut Parts) {
        parts.tools("bar", vec![Tool::new("add", "Add"), Tool::new("more", "More").at_end()]);
        parts.below();
        if !self.is_narrow {
            parts.head("names", "Symbols", Vec::new());
            parts.beside(200.0);
        }
        parts.own("ground", None, Ground::default, |_| {});
        if !self.is_narrow {
            parts.aside(260.0);
            parts.head("values", "Values", Vec::new());
        }
        if let Some(side) = self.open {
            parts.over("open", side, 200.0);
            parts.head("opened", "Symbols", vec![Tool::new("again", "Again")]);
        }
        parts.status("foot", "One comma is missing", Tone::Danger, vec![Tool::new("go", "Go There")]);
    }

    fn sized(&mut self, size: Vec2) -> bool {
        let was = std::mem::replace(&mut self.is_narrow, size.x < 700.0);
        was != self.is_narrow
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match &said {
            Said::Beside => self.open = None,
            Said::Own(Action::Custom(button)) => self.pressed.clone_from(button),
            _ => {}
        }
        self.said.push((part, said));
    }

    fn menu(&self, part: &'static str, _at: Option<usize>) -> MenuEntries<String> {
        let mut menu = MenuEntries::new();
        if part == "ground" {
            menu.add("About What Was Pressed", self.pressed.clone());
        }
        menu
    }

    fn picked(&mut self, pick: String, _ctx: &mut EventCtx) {
        self.said.push(("menu", Said::Pressed(pick)));
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }
}

struct Shown {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    room: Rect,
}

impl Shown {
    fn new(wide: f32, tools: Tools) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(View::of(tools));
        ui.set_style(id, Style { fill: Fill::Both, ..Style::default() });
        let room = Rect::new(0.0, 0.0, wide, 500.0);
        let mut shown = Self { ui, id, input: InputState::default(), room };
        shown.frame();
        shown
    }

    fn frame(&mut self) -> Vec<(&'static str, Said)> {
        self.ui.update(&self.input, self.room, 1.0 / 60.0);
        self.input.end_frame();
        self.ui.draw(&mut Canvas::new(), 1.0);
        std::mem::take(&mut self.view().said)
    }

    fn view(&mut self) -> &mut View<Tools> {
        self.ui.get_mut(self.id).unwrap()
    }

    fn place(&mut self, spot: Spot) -> Rect {
        let room = self.room;
        self.view().place_of(room, spot).unwrap()
    }

    fn press(&mut self, at: Vec2, button: MouseButton) -> Vec<(&'static str, Said)> {
        self.input.push(InputEvent::moved(at));
        let mut said = self.frame();
        for down in [true, false] {
            self.input.push(InputEvent::mouse(button, down, at));
            said.extend(self.frame());
        }
        said
    }

    fn button(&mut self, part: &'static str, at: usize) -> Rect {
        let room = self.room;
        self.view().button_place(room, part, at).unwrap()
    }
}

#[test]
fn a_wide_one_has_a_bar_three_columns_and_a_line_below_them() {
    let mut shown = Shown::new(1000.0, Tools::default());
    let ground = shown.place(Spot::Own("ground"));
    let top = height::HEAD + line::THIN;
    let sides = 200.0 + 260.0 + line::THIN * 2.0;
    let expected = Rect::new(200.0 + line::THIN, top, 1000.0 - sides, 500.0 - top - height::BUTTON);
    assert_eq!(ground, expected);
    let foot = shown.button("foot", 0);
    assert_eq!(foot.y, 500.0 - height::BUTTON);
    let bar = shown.button("bar", 0);
    assert_eq!(bar.center().y, height::HEAD * 0.5, "in the middle of the bar");
}

#[test]
fn a_button_at_the_end_stands_at_the_right_edge() {
    let mut shown = Shown::new(1000.0, Tools::default());
    let [first, last] = [0, 1].map(|at| shown.button("bar", at));
    assert_eq!(first.x, space::NEAR);
    assert_eq!(last.right(), 1000.0 - space::NEAR);
    // Without room for that they stand one after the other.
    let mut shown = Shown::new(110.0, Tools::default());
    let [first, last] = [0, 1].map(|at| shown.button("bar", at));
    assert!(last.y > first.y || last.x > first.right());
}

#[test]
fn a_model_hears_how_large_it_is_before_it_is_drawn() {
    let mut shown = Shown::new(600.0, Tools::default());
    assert_eq!(shown.place(Spot::Own("ground")).width, 600.0, "the canvas has all of it");
    shown.room.width = 900.0;
    shown.frame();
    assert_eq!(shown.place(Spot::Own("ground")).x, 200.0 + line::THIN);
}

fn narrow(side: Side) -> Shown {
    Shown::new(600.0, Tools { open: Some(side), ..Tools::default() })
}

#[test]
fn a_list_opens_over_the_rest_which_keeps_its_place() {
    for (side, x) in [(Side::Left, 0.0), (Side::Right, 400.0)] {
        let mut shown = narrow(side);
        assert_eq!(shown.place(Spot::Own("ground")).width, 600.0);
        let button = shown.button("opened", 0);
        assert!(button.x > x && button.right() < x + 200.0, "{side:?}");
        let said = shown.press(button.center(), MouseButton::Left);
        assert_eq!(said, [("opened", Said::Pressed("again".into()))], "the canvas below has nothing of it");
    }
}

#[test]
fn a_press_beside_it_goes_on_to_what_is_there() {
    let mut shown = narrow(Side::Left);
    let said = shown.press(Vec2::new(400.0, 200.0), MouseButton::Left);
    let on_ground = ("ground", Said::Own(Action::Custom("Left".into())));
    assert_eq!(said, [("open", Said::Beside), on_ground]);
    // The bar isn't covered by it, and its button may be the one that closes it.
    let mut shown = narrow(Side::Left);
    let bar = shown.button("bar", 1).center();
    assert_eq!(shown.press(bar, MouseButton::Left), [("bar", Said::Pressed("more".into()))]);
    let foot = shown.button("foot", 0).center();
    assert_eq!(shown.press(foot, MouseButton::Left), [("foot", Said::Pressed("go".into()))]);
}

#[test]
fn the_pointer_is_nowhere_for_what_is_covered() {
    let mut shown = narrow(Side::Left);
    let over = |shown: &mut Shown, x: f32| {
        shown.input.push(InputEvent::moved(Vec2::new(x, 200.0)));
        shown.frame();
        let room = shown.room;
        let view = shown.view();
        view.own::<Ground>("ground").unwrap().over.filter(|point| room.contains(*point)).is_some()
    };
    assert!(over(&mut shown, 400.0));
    assert!(!over(&mut shown, 100.0));
    assert!(over(&mut shown, 401.0));
}

#[test]
fn a_menu_on_a_canvas_is_about_what_the_press_chose() {
    let mut shown = Shown::new(600.0, Tools::default());
    let at = Vec2::new(300.0, 200.0);
    let said = shown.press(at, MouseButton::Right);
    assert_eq!(said, [("ground", Said::Own(Action::Custom("Right".into())))]);
    let entry = at + Vec2::new(30.0, space::TIGHT + 12.0);
    let said = shown.press(entry, MouseButton::Left);
    assert_eq!(said, [("menu", Said::Pressed("Right".into()))]);
}
