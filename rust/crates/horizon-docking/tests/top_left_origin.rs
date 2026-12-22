//! The workspace arranges in the screen's coordinates, origin top left with y growing down: a header is the top
//! of its group, the first half of a vertical split is the upper one, a floating window has its title on top and
//! its grip in the bottom right corner, and Top/Bottom edges are the upper and lower ones. (The C# engine is y up;
//! the port draws straight onto a y down screen.)

use glam::Vec2;
use horizon_core::Rect;
use horizon_docking::{DockDropZone, DockHit, DockPane, DockSide, DockWorkspace};

const AREA: Rect = Rect::new(0.0, 0.0, 1200.0, 800.0);
const HEADER_H: f32 = 28.0;
const SPLITTER: f32 = 4.0;

fn workspace() -> DockWorkspace {
    let mut ws = DockWorkspace::new();
    ws.set_has_center_slot(true);
    for (id, side, ratio) in [
        ("tools", DockSide::Left, 0.2),
        ("console", DockSide::Bottom, 0.25),
    ] {
        let mut pane = DockPane::new(id);
        pane.default_side = side;
        pane.default_ratio = ratio;
        ws.register_pane(pane).expect("register");
    }
    ws.arrange(AREA, HEADER_H, SPLITTER);
    ws
}

fn group_of<'a>(ws: &'a DockWorkspace, pane: &str) -> &'a horizon_docking::ArrangedGroup {
    ws.arranged_groups()
        .iter()
        .find(|g| g.active_pane_id.as_deref() == Some(pane))
        .expect("group")
}

#[test]
fn a_header_is_the_top_of_its_group_and_the_body_is_under_it() {
    let ws = workspace();
    let group = group_of(&ws, "console");
    assert_eq!(group.header_rect.y, group.rect.y);
    assert_eq!(group.header_rect.height, HEADER_H);
    assert_eq!(group.body_rect.y, group.header_rect.bottom());
    assert!((group.body_rect.bottom() - group.rect.bottom()).abs() < 0.01);
    for tab in &group.tabs {
        assert_eq!(tab.rect.y, group.header_rect.y);
    }
}

#[test]
fn the_first_of_a_vertical_split_is_the_upper_one_and_the_splitter_is_between() {
    let ws = workspace();
    let center = ws.arranged_center().expect("center");
    let console = group_of(&ws, "console");
    assert!(
        center.bottom() <= console.rect.y + 0.01,
        "center above console"
    );
    let splitter = ws
        .arranged_splitters()
        .iter()
        .find(|s| s.visual_rect.width > s.visual_rect.height)
        .expect("a horizontal bar between center and console");
    assert!(splitter.visual_rect.y >= center.bottom() - 0.01);
    assert!(splitter.visual_rect.bottom() <= console.rect.y + 0.01);
}

#[test]
fn dragging_a_horizontal_splitter_down_gives_the_upper_pane_more() {
    let mut ws = workspace();
    let before = ws.arranged_center().expect("center").height;
    let bar = ws
        .arranged_splitters()
        .iter()
        .find(|s| s.visual_rect.width > s.visual_rect.height)
        .expect("splitter")
        .visual_rect
        .center();
    assert!(matches!(ws.pointer_down(bar), DockHit::Splitter { .. }));
    ws.pointer_drag(bar + Vec2::new(0.0, 40.0));
    ws.pointer_up(bar + Vec2::new(0.0, 40.0));
    ws.arrange(AREA, HEADER_H, SPLITTER);
    assert!(ws.arranged_center().expect("center").height > before + 30.0);
}

#[test]
fn a_floating_window_has_its_title_on_top_and_its_grip_at_the_bottom_right() {
    let mut ws = workspace();
    assert!(ws.float_pane("tools", Some(Rect::new(300.0, 200.0, 320.0, 260.0))));
    ws.arrange(AREA, HEADER_H, SPLITTER);
    let float = ws.arranged_floating().first().expect("floating");
    assert_eq!(float.window_rect, Rect::new(300.0, 200.0, 320.0, 260.0));
    assert_eq!(float.title_rect.y, float.window_rect.y);
    assert_eq!(float.body_rect.y, float.title_rect.bottom());
    assert!(float.grip_rect.right() <= float.window_rect.right() + 0.01);
    assert!((float.grip_rect.bottom() - float.window_rect.bottom()).abs() < 0.01);
    assert!(matches!(
        ws.hit_test(float.title_rect.center()),
        DockHit::FloatingTitle { .. }
    ));
}

#[test]
fn dragging_the_grip_down_and_right_grows_the_window_and_keeps_its_top_left() {
    let mut ws = workspace();
    ws.float_pane("tools", Some(Rect::new(300.0, 200.0, 320.0, 260.0)));
    ws.arrange(AREA, HEADER_H, SPLITTER);
    let grip = ws.arranged_floating()[0].grip_rect.center();
    ws.pointer_down(grip);
    ws.pointer_drag(grip + Vec2::new(60.0, 40.0));
    ws.pointer_up(grip + Vec2::new(60.0, 40.0));
    ws.arrange(AREA, HEADER_H, SPLITTER);
    let window = ws.arranged_floating()[0].window_rect;
    assert!((window.x - 300.0).abs() < 0.01 && (window.y - 200.0).abs() < 0.01);
    assert!((window.width - 380.0).abs() < 0.01);
    assert!((window.height - 300.0).abs() < 0.01);
}

#[test]
fn the_upper_edge_is_top_and_the_lower_is_bottom() {
    let ws = workspace();
    let center = ws.arranged_center().expect("center");
    // clear of the workspace's own 16 px edge, inside the center's outer quarter
    let near_top = Vec2::new(center.center().x, center.y + 40.0);
    let near_bottom = Vec2::new(center.center().x, center.bottom() - 40.0);
    let top = ws
        .resolve_drop_target(near_top, Some("tools"), false)
        .expect("top target");
    let bottom = ws
        .resolve_drop_target(near_bottom, Some("tools"), false)
        .expect("bottom target");
    assert_eq!(top.zone, DockDropZone::Top);
    assert_eq!(bottom.zone, DockDropZone::Bottom);
    assert!(top.preview_rect.y <= center.y + 0.01, "the upper half");
    assert!(
        bottom.preview_rect.bottom() >= center.bottom() - 0.01,
        "the lower half"
    );
    assert!(top.preview_rect.bottom() <= bottom.preview_rect.y + center.height * 0.5);
}

#[test]
fn the_workspace_edges_are_the_screens() {
    let ws = workspace();
    let top = ws
        .resolve_drop_target(Vec2::new(600.0, 8.0), Some("tools"), false)
        .expect("edge target");
    let bottom = ws
        .resolve_drop_target(Vec2::new(600.0, 792.0), Some("tools"), false)
        .expect("edge target");
    assert_eq!(top.zone, DockDropZone::WorkspaceTop);
    assert_eq!(bottom.zone, DockDropZone::WorkspaceBottom);
    assert!(top.preview_rect.y < 100.0);
    assert!(bottom.preview_rect.bottom() > 700.0);
}
