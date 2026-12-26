//! A window with several UIs in it, such as a document and the panes of a dock, has one keyboard. What had it in another
//! UI keeps its place but shows no caret meanwhile.

use std::cell::Cell;
use std::rc::Rc;

use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_docking::{DockPane, DockSide};
use horizon_graphics::{Canvas, Font};
use horizon_input::InputState;
use horizon_ui::dock_widget::{DockHost, DockPaneView};
use horizon_ui::editor::CodeEditor;
use horizon_ui::{EventCtx, Paint, Ui, Widget};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

/// Notes whether it had the keyboard when it was ticked and when it was drawn.
#[derive(Clone, Default)]
struct Notes {
    ticked: Rc<Cell<bool>>,
    drawn: Rc<Cell<bool>>,
}

impl Widget for Notes {
    fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
        vec2(100.0, 20.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        self.drawn.set(ctx.focused);
    }
    fn tick(&mut self, ctx: &mut EventCtx, _: f32) {
        self.ticked.set(ctx.focused);
    }
    fn focusable(&self) -> bool {
        true
    }
}

fn frame(ui: &mut Ui) {
    ui.update(&InputState::default(), SCREEN, 1.0 / 60.0);
    ui.draw(&mut Canvas::new(), 1.0);
}

#[test]
fn an_editor_without_the_keyboard_of_the_window_asks_for_no_frame_to_blink() {
    let mut ui = Ui::new();
    let id = ui.add(CodeEditor::new("let a = 1;"));
    ui.set_keyboard_focus(Some(id));
    frame(&mut ui);
    assert!(ui.redraw_after_seconds().is_some_and(|after| after <= 0.53));

    ui.set_keyboard_elsewhere(true);
    assert!(ui.needs_redraw(), "the caret has to go");
    for _ in 0..3 {
        frame(&mut ui);
    }
    assert_eq!(
        (ui.focused(), ui.redraw_after_seconds()),
        (Some(id), None),
        "it has its place, and nothing blinks"
    );

    ui.set_keyboard_elsewhere(false);
    frame(&mut ui);
    assert!(ui.redraw_after_seconds().is_some());
}

#[test]
fn one_pane_of_a_dock_shows_the_keyboard() {
    let mut dock = DockHost::new();
    let notes = [("left", DockSide::Left), ("right", DockSide::Right)].map(|(id, side)| {
        let mut pane = DockPane::new(id);
        pane.default_side = side;
        dock.register_pane(pane, DockPaneView::new(id, id))
            .expect("a pane");
        let notes = Notes::default();
        let ui = dock.pane_ui_mut(id);
        let widget = ui.add(notes.clone());
        ui.set_keyboard_focus(Some(widget));
        notes
    });
    let mut ui = Ui::new();
    let id = ui.add(dock);
    // In the second frame the tick knows of it too.
    let shown = |ui: &mut Ui| {
        frame(ui);
        frame(ui);
        for notes in &notes {
            assert_eq!(notes.ticked, notes.drawn);
        }
        [0, 1].map(|pane| notes[pane].drawn.get())
    };
    for (pane, wanted) in [("left", [true, false]), ("right", [false, true])] {
        assert!(ui.get::<DockHost>(id).expect("the dock").focus_pane(pane));
        assert_eq!(shown(&mut ui), wanted, "{pane}");
    }

    // The document beside the panes has it, and then something over all of them.
    let dock = |ui: &Ui, center, elsewhere| {
        let dock = ui.get::<DockHost>(id).expect("the dock");
        dock.set_center_working(center);
        dock.set_keyboard_elsewhere(elsewhere);
    };
    for (center, elsewhere, wanted) in [
        (true, false, [false; 2]),
        (false, true, [false; 2]),
        (false, false, [false, true]),
    ] {
        dock(&ui, center, elsewhere);
        assert_eq!(shown(&mut ui), wanted, "{center} {elsewhere}");
    }
}
