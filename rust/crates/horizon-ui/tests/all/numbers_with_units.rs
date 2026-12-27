//! A number with its unit, and a slider before it.

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::{Fill, Style};
use horizon_ui::controls::NumericBox;
use horizon_ui::units::Unit;
use horizon_ui::{Action, Ui, WidgetId};

const ROOM: Rect = Rect::new(0.0, 0.0, 300.0, 30.0);

struct Field {
    ui: Ui,
    id: WidgetId,
    input: InputState,
    time: f64,
}

impl Field {
    fn new(number: NumericBox) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(number);
        ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Style::default()
            },
        );
        let mut field = Self {
            ui,
            id,
            input: InputState::default(),
            time: 0.0,
        };
        field.does(InputEvent::moved(Vec2::new(-5.0, -5.0)));
        field
    }

    fn does(&mut self, event: InputEvent) {
        self.time += 0.5;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, ROOM, 0.02);
        self.input.end_frame();
    }

    fn mouse(&mut self, down: bool, x: f32) {
        self.does(InputEvent::mouse(
            MouseButton::Left,
            down,
            Vec2::new(x, 15.0),
        ));
    }

    fn number(&self) -> &NumericBox {
        self.ui.get(self.id).expect("the number")
    }

    fn types(&mut self, text: &str) {
        self.ui.set_focus(Some(self.id));
        self.ui
            .get_mut::<NumericBox>(self.id)
            .expect("the number")
            .set_empty(true);
        self.does(InputEvent::Text(text.into()));
        self.does(InputEvent::key(Key::Enter, true));
    }
}

#[test]
fn a_share_is_shown_and_typed_in_percent() {
    let mut field = Field::new(NumericBox::new(0.25).with_unit(Unit::PERCENT));
    assert_eq!(field.number().text(), "25");
    field.types("40 %");
    assert_eq!((field.number().value, field.number().text()), (0.4, "40"));
    field.does(InputEvent::key(Key::Up, true));
    assert_eq!(
        field.number().text(),
        "41",
        "the arrow keys go by one of the unit"
    );
}

#[test]
fn a_time_of_day_is_typed_as_a_clock_has_it() {
    let mut field = Field::new(NumericBox::new(10.2).with_unit(Unit::CLOCK));
    assert_eq!(field.number().text(), "10:12");
    field.types("7:30");
    assert_eq!(
        (field.number().value, field.number().text()),
        (7.5, "07:30")
    );
}

#[test]
fn the_slider_goes_over_its_range_and_typing_beyond_it() {
    let number = NumericBox::new(5.0)
        .with_unit(Unit::METRES)
        .with_slider(0.0, 10.0);
    let mut field = Field::new(number);
    field.mouse(true, 2.0);
    assert_eq!(field.number().value, 0.0);
    field.does(InputEvent::moved(Vec2::new(290.0, 80.0)));
    assert_eq!(
        field.number().value,
        10.0,
        "it follows the pointer past its end"
    );
    field.mouse(false, 290.0);
    let changes = field
        .ui
        .drain_actions()
        .filter(|(_, action)| *action == Action::Changed)
        .count();
    assert_eq!(changes, 2);
    field.does(InputEvent::moved(Vec2::new(2.0, 15.0)));
    assert_eq!(field.number().value, 10.0, "it was let go");
    field.types("25");
    assert_eq!(field.number().value, 25.0);
}
