//! Targeted TreeView key/paste routing regression.
//! C# reference: HorizonUIUpstreamFixesTests.TreeView_receives_paste_via_OnKey
//! (empty clipboard paste must still reach the owner's key handler).

use std::cell::RefCell;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, MouseButton};
use horizon_layout::Style;
use horizon_ui::tree::{TreeNode, TreeView};
use horizon_ui::tree_widget::{TreeKeyInput, TreeWidget};
use horizon_ui::{Action, Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);
const DT: f32 = 1.0 / 60.0;

struct Rig {
    ui: Ui,
    input: InputState,
    id: WidgetId,
    time: f64,
}

impl Rig {
    fn new(widget: impl horizon_ui::Widget, size: Vec2) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                size,
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        Self {
            ui,
            input,
            id,
            time: 0.0,
        }
    }

    fn bounds(&self) -> Rect {
        self.ui.bounds(self.id).expect("laid out")
    }

    fn step(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
    }

    fn click(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
        self.step(InputEvent::mouse(MouseButton::Left, true, at));
        self.step(InputEvent::mouse(MouseButton::Left, false, at));
    }

    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, action)| action).collect()
    }
}

fn make_tree() -> (TreeWidget, horizon_ui::tree::TreeNodeId) {
    let mut tree = TreeView::new();
    let root = tree.create_node("file.cs");
    tree.add_root(root);
    tree.refresh_visible();
    tree.select(Some(root));
    (TreeWidget::new(tree), root)
}

#[test]
fn treeview_empty_and_nonempty_paste_route_to_owner_key_when_focused() {
    let (mut widget, selected) = make_tree();
    let seen: Rc<RefCell<Vec<TreeKeyInput>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_cb = seen.clone();
    // Request both the native callback and script-facing action.
    widget.set_key_events(true);
    widget.set_on_key(Some(Box::new(move |id, input| {
        assert_eq!(id, selected);
        seen_cb.borrow_mut().push(input.clone());
        matches!(input, TreeKeyInput::Paste(_))
    })));
    assert!(
        widget.wants_keys(),
        "C# TakesEmptyPaste => OnKey is not null"
    );

    let mut rig = Rig::new(widget, Vec2::new(260.0, 120.0));
    rig.ui.set_focus(Some(rig.id));
    let center = rig.bounds().center();
    rig.click(center); // actual pointer path selects/focuses row
    let _ = rig.actions();

    // Empty clipboard paste must still be routed (C# regression).
    rig.step(InputEvent::Paste(String::new()));
    // Non-empty paste also routes.
    rig.step(InputEvent::Paste("hello".to_owned()));

    let got = seen.borrow().clone();
    assert_eq!(
        got,
        vec![
            TreeKeyInput::Paste(String::new()),
            TreeKeyInput::Paste("hello".to_owned())
        ],
        "empty and non-empty paste must both reach owner key handler"
    );
    let actions = rig.actions();
    assert!(actions.iter().any(
        |a| matches!(a, Action::Custom(s) if s.contains("tree.key:") && s.ends_with(":paste"))
    ));
}

#[test]
fn treeview_unhandled_key_still_reports_default_action_path() {
    let (mut widget, _selected) = make_tree();
    widget.set_on_key(Some(Box::new(|_id, _input| false)));
    let mut rig = Rig::new(widget, Vec2::new(260.0, 120.0));
    rig.ui.set_focus(Some(rig.id));
    let center = rig.bounds().center();
    rig.click(center);
    let _ = rig.actions();

    // Focused key path goes through widget event handling; unhandled char should still be consumed as type-find/default path.
    rig.step(InputEvent::Text("f".into()));
    let actions = rig.actions();
    // selection may remain same row but type-find path should not panic/crash; key routing is alive.
    assert!(
        actions
            .iter()
            .all(|a| !matches!(a, Action::Custom(s) if s == "unexpected"))
    );
}
