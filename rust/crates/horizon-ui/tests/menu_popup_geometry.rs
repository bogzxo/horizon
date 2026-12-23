use glam::Vec2;
use horizon_core::{Origin, Rect};
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_layout::Style;
use horizon_ui::{
    Action, Ui,
    commands::{MenuItemModel, MenuModel},
    menus::MenuBar,
};

const VIEW: Rect = Rect::new(12., 25., 640., 400.);
fn click(ui: &mut Ui, at: Vec2) {
    for phase in [Phase::Down, Phase::Up] {
        let mut input = InputState::default();
        input.push(InputEvent::Pointer(Pointer::mouse(
            phase,
            at,
            MouseButton::Left,
        )));
        ui.update(&input, VIEW, 0.016);
    }
}
/// Lets the entrance of a popup end, it comes up a little smaller and lower than it stays.
fn settle(ui: &mut Ui) {
    for _ in 0..60 {
        ui.update(&InputState::default(), VIEW, 0.016);
    }
}
#[test]
fn menu_rows_hit_the_painted_popup_above_and_below_in_offset_viewports() {
    for low in [false, true] {
        let mut bar = MenuBar::new();
        let root = bar.add_menu_title("&File");
        bar.add_item_action(root, "Clear", 1, "");
        bar.add_item_action(root, "Save", 2, "");
        let mut ui = Ui::new();
        let id = ui.add(bar);
        ui.set_style(
            id,
            Style {
                anchor: if low {
                    Origin::BottomLeft
                } else {
                    Origin::TopLeft
                },
                size: Vec2::new(400., 28.),
                ..Default::default()
            },
        );
        ui.update(&InputState::default(), VIEW, 0.);
        let title = ui.bounds(id).unwrap();
        click(&mut ui, title.min() + Vec2::new(15., 14.));
        settle(&mut ui);
        let popup = ui.overlay_rect(id).unwrap();
        if low {
            assert_eq!(popup.bottom(), title.y);
        } else {
            assert_eq!(popup.y, title.bottom());
        }
        let mut canvas = Canvas::new();
        ui.draw(&mut canvas, 1.);
        assert!(canvas.quad_geometry().any(|(_, r)| r == popup));
        let at = popup.min() + Vec2::splat(16.);
        assert_eq!(ui.hit_test(at), Some(id));
        click(&mut ui, at);
        assert_eq!(
            ui.drain_actions().collect::<Vec<_>>(),
            [(id, Action::Command(1))]
        );
        settle(&mut ui);
        assert!(ui.overlay_rect(id).is_none());
        assert_eq!(ui.captured(), None);
    }
}

#[test]
fn nested_popup_flips_left_at_the_right_edge_and_invokes_its_child() {
    let mut bar = MenuBar::new();
    let root = bar.add_menu_title("File");
    let mut sub = MenuModel::new("Recent");
    sub.add_item(MenuItemModel::action(3, "A"));
    bar.add_nested_menu(root, sub);
    let mut ui = Ui::new();
    let id = ui.add(bar);
    ui.set_style(
        id,
        Style {
            anchor: Origin::TopRight,
            size: Vec2::new(100., 28.),
            ..Default::default()
        },
    );
    ui.update(&InputState::default(), VIEW, 0.);
    let title = ui.bounds(id).unwrap();
    click(&mut ui, title.min() + Vec2::splat(12.));
    let parent = ui.overlay_rect(id).unwrap();
    click(&mut ui, parent.min() + Vec2::splat(16.));
    settle(&mut ui);
    let union = ui.overlay_rect(id).unwrap();
    assert!(union.x < parent.x && union.right() <= VIEW.right());
    let mut canvas = Canvas::new();
    ui.draw(&mut canvas, 1.);
    let child = canvas
        .quad_geometry()
        .map(|(_, r)| r)
        .find(|r| r.x == union.x && r.width >= 180.)
        .unwrap();
    assert!((child.y - parent.y).abs() <= 3.);
    click(&mut ui, child.min() + Vec2::splat(16.));
    assert_eq!(
        ui.drain_actions().collect::<Vec<_>>(),
        [(id, Action::Command(3))]
    );
}
