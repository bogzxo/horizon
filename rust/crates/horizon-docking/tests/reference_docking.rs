//! Behavioral reference tests for `horizon_docking::DockWorkspace` and serialization.
//!
//! C# reference sources:
//! - `horizon/Horizon.Tests/UI/DockWorkspaceTests.cs`
//! - `horizon/Horizon.Tests/UI/DockLayoutSerializerTests.cs`
//!
//! Known public API gaps intentionally NOT stubbed (awaiting production implementation):
//! - `DockWorkspace::reset_layout(&mut self)` (C# `DockWorkspace.ResetLayout()`)
//! - `DockLayoutState::{to_hidl, from_hidl}` / `DockLayoutSerializer::{SerializeHidl, DeserializeHidl}`
//! - `DockZoneHost` occupancy/bounds host and `DockWorkspace::{begin,update,end}_external_pane_drag`
//! - `DockWorkspace::on_layout_changed` / release-only layout change callback

use glam::Vec2;
use horizon_core::Rect;
use horizon_docking::{
    DockDropTarget, DockDropZone, DockFloatingState, DockHit, DockLayoutNode, DockLayoutState,
    DockPane, DockSide, DockSplitNode, DockSplitOrientation, DockTabGroupNode, DockWorkspace,
};

const CONTENT: Rect = Rect::new(0.0, 0.0, 1200.0, 800.0);
const HEADER_H: f32 = 28.0;
const SPLITTER_SIZE: f32 = 4.0;

fn create_sample_workspace(width: f32, height: f32) -> DockWorkspace {
    let mut ws = DockWorkspace::new();
    ws.set_has_center_slot(true);

    let mut scene = DockPane::new("scene");
    scene.default_side = DockSide::Left;
    scene.default_ratio = 0.20;
    scene.min_size = Vec2::new(160.0, 100.0);
    ws.register_pane(scene).expect("register scene");

    let mut inspector = DockPane::new("inspector");
    inspector.default_side = DockSide::Right;
    inspector.default_ratio = 0.25;
    inspector.min_size = Vec2::new(180.0, 100.0);
    ws.register_pane(inspector).expect("register inspector");

    let mut console = DockPane::new("console");
    console.default_side = DockSide::Bottom;
    console.default_ratio = 0.25;
    console.min_size = Vec2::new(160.0, 110.0);
    ws.register_pane(console).expect("register console");

    ws.arrange(Rect::new(0.0, 0.0, width, height), HEADER_H, SPLITTER_SIZE);
    ws
}

fn find_tab_group<'a>(
    node: Option<&'a DockLayoutNode>,
    pane_id: &str,
) -> Option<&'a DockTabGroupNode> {
    match node? {
        DockLayoutNode::Tabs(group) => {
            if group.pane_ids.iter().any(|id| id == pane_id) {
                Some(group)
            } else {
                None
            }
        }
        DockLayoutNode::Split(split) => find_tab_group(Some(&split.first), pane_id)
            .or_else(|| find_tab_group(Some(&split.second), pane_id)),
    }
}

fn body_of(ws: &DockWorkspace, pane_id: &str) -> Rect {
    ws.arranged_groups()
        .iter()
        .find(|g| g.active_pane_id.as_deref() == Some(pane_id))
        .map(|g| g.body_rect)
        .or_else(|| {
            ws.arranged_floating()
                .iter()
                .find(|f| f.pane_id == pane_id)
                .map(|f| f.body_rect)
        })
        .expect("pane should be arranged")
}

fn header_of(ws: &DockWorkspace, pane_id: &str) -> Rect {
    ws.arranged_groups()
        .iter()
        .find(|g| g.active_pane_id.as_deref() == Some(pane_id))
        .map(|g| g.header_rect)
        .or_else(|| {
            ws.arranged_floating()
                .iter()
                .find(|f| f.pane_id == pane_id)
                .map(|f| f.title_rect)
        })
        .expect("pane header should be arranged")
}

#[test]
fn register_pane_and_center_content_arrange_regions_with_min_size_clamping() {
    // C#: DockWorkspaceTests.RegisterPane_and_CenterContent_arrange_regions_with_min_size_clamping
    let mut ws = create_sample_workspace(CONTENT.width, CONTENT.height);

    let left = body_of(&ws, "scene");
    let right = body_of(&ws, "inspector");
    let bottom = body_of(&ws, "console");
    let center = ws.arranged_center().expect("center slot arranged");

    assert!(left.width >= 160.0);
    assert!(right.width >= 180.0);
    assert!(bottom.height >= 110.0);
    assert!(center.width > 0.0 && center.height > 0.0);

    // Top-left origin: Left < Center < Right horizontally; Center above Bottom header vertically.
    assert!(left.right() <= center.x + 0.01);
    assert!(center.right() <= right.x + 0.01);
    let bottom_header = header_of(&ws, "console");
    assert!(center.bottom() <= bottom_header.y + 0.01);

    // Aggressive viewport shrink clamps without negative dimensions or collapsing proportions.
    ws.arrange(Rect::new(0.0, 0.0, 480.0, 320.0), HEADER_H, SPLITTER_SIZE);
    let shrunk_left = body_of(&ws, "scene");
    let shrunk_right = body_of(&ws, "inspector");
    let shrunk_center = ws.arranged_center().expect("center slot after shrink");
    assert!(shrunk_left.width >= 120.0);
    assert!(shrunk_right.width >= 120.0);
    assert!(shrunk_center.width > 0.0 && shrunk_center.height > 0.0);
}

#[test]
fn interactive_drag_docks_left_to_right_creates_tabs_floats_and_redocks_to_bottom() {
    // C#: DockWorkspaceTests.Interactive_drag_docks_left_to_right_creates_tabs_floats_and_redocks_to_bottom
    let mut ws = create_sample_workspace(1200.0, 800.0);

    // 1. Drag "scene" header onto the center of "inspector" -> creates a Tab group.
    let left_header = header_of(&ws, "scene").center();
    let right_center = body_of(&ws, "inspector").center();

    let preview = ws
        .resolve_drop_target(right_center, Some("scene"), true)
        .expect("tab drop target");
    assert_eq!(preview.zone, DockDropZone::Tab);
    assert_eq!(preview.target_pane_id.as_deref(), Some("inspector"));

    ws.pointer_down(left_header);
    ws.pointer_drag(left_header + Vec2::new(12.0, 0.0));
    ws.pointer_drag(right_center);
    assert!(ws.pointer_up(right_center));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);

    let tabbed_state = ws.capture_layout();
    assert_eq!(
        find_tab_group(tabbed_state.root.as_ref(), "scene"),
        find_tab_group(tabbed_state.root.as_ref(), "inspector")
    );
    assert_eq!(ws.active_pane_id(), Some("scene"));

    // Click first tab ("inspector") switches active pane without tearing off.
    let group = ws
        .arranged_groups()
        .iter()
        .find(|g| g.pane_ids.iter().any(|id| id == "inspector"))
        .expect("merged tab group");
    assert_eq!(group.pane_ids, vec!["inspector", "scene"]);
    let first_tab = group.tabs[0].rect.center();
    ws.pointer_down(first_tab);
    ws.pointer_up(first_tab);
    assert_eq!(ws.active_pane_id(), Some("inspector"));

    // 2. Drag tab 1 ("scene") into neutral center slot -> floats cleanly.
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);
    let scene_tab = ws
        .arranged_groups()
        .iter()
        .flat_map(|g| g.tabs.iter())
        .find(|t| t.pane_id == "scene")
        .expect("scene tab rect")
        .rect
        .center();
    let neutral_center = ws.arranged_center().expect("center rect").center();

    ws.pointer_down(scene_tab);
    ws.pointer_drag(scene_tab + Vec2::new(-16.0, 16.0));
    ws.pointer_drag(neutral_center);
    assert!(ws.pointer_up(neutral_center));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);

    let floating_state = ws.capture_layout();
    assert_eq!(floating_state.floating.len(), 1);
    assert_eq!(floating_state.floating[0].pane_id, "scene");

    // 3. Drag floating "scene" title bar onto bottom workspace edge -> re-docks.
    let float_title = header_of(&ws, "scene").center();
    let bottom_edge = Vec2::new(600.0, 792.0);
    ws.pointer_down(float_title);
    ws.pointer_drag(float_title + Vec2::new(0.0, 20.0));
    ws.pointer_drag(bottom_edge);
    assert!(ws.pointer_up(bottom_edge));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);

    assert!(ws.capture_layout().floating.is_empty());
    assert!(ws.is_pane_visible("scene"));
}

#[test]
fn splitter_drag_resizes_panes_and_clamps_to_min_size() {
    // C#: DockWorkspaceTests.Splitter_drag_resizes_panes_and_clamps_to_MinSize_and_fires_OnLayoutChanged_only_on_release
    let mut ws = create_sample_workspace(1000.0, 600.0);

    let left = body_of(&ws, "scene");
    let splitter_pt = Vec2::new(left.right() + SPLITTER_SIZE * 0.5, left.center().y);
    let initial_w = left.width;

    ws.pointer_down(splitter_pt);
    ws.pointer_drag(splitter_pt + Vec2::new(120.0, 0.0));
    ws.arrange(Rect::new(0.0, 0.0, 1000.0, 600.0), HEADER_H, SPLITTER_SIZE);
    assert!(body_of(&ws, "scene").width > initial_w + 100.0);

    // Dragging extreme left must respect scene's MinSize.x (160).
    ws.pointer_drag(Vec2::new(10.0, splitter_pt.y));
    ws.arrange(Rect::new(0.0, 0.0, 1000.0, 600.0), HEADER_H, SPLITTER_SIZE);
    assert!((body_of(&ws, "scene").width - 160.0).abs() <= 1.0);
    assert!(ws.pointer_up(Vec2::new(10.0, splitter_pt.y)));
}

#[test]
fn visibility_toggle_and_remembered_tab_order_and_floating_redock_reuse() {
    // C#: DockWorkspaceTests.Visibility_toggle_collapses_split_and_restores_exact_dock_and_float_positions
    // plus remembered tab order and sibling reuse on redock.
    let mut ws = create_sample_workspace(1200.0, 800.0);

    // Adjust Left ratio away from default so restoration proves saved ratio reuse.
    let left = body_of(&ws, "scene");
    let splitter_pt = Vec2::new(left.right() + SPLITTER_SIZE * 0.5, left.center().y);
    ws.pointer_down(splitter_pt);
    ws.pointer_drag(splitter_pt + Vec2::new(90.0, 0.0));
    ws.pointer_up(splitter_pt + Vec2::new(90.0, 0.0));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);

    let resized_left_w = body_of(&ws, "scene").width;
    let center_before_hide = ws.arranged_center().expect("center").width;

    // Hide docked pane -> expands CenterContent cleanly.
    assert!(ws.set_pane_visible("scene", false));
    assert!(!ws.is_pane_visible("scene"));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);
    assert!(ws.arranged_center().expect("center").width > center_before_hide + 100.0);

    // Re-show docked pane -> restores exact previous Left width!
    assert!(ws.set_pane_visible("scene", true));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);
    assert!((body_of(&ws, "scene").width - resized_left_w).abs() <= 1.5);

    // Float Inspector at explicit rect, hide it, re-show -> restores exact floating bounds.
    let custom_float = Rect::new(300.0, 220.0, 380.0, 300.0);
    assert!(ws.float_pane("inspector", Some(custom_float)));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);
    assert!(ws.toggle_pane("inspector"));
    assert!(!ws.is_pane_visible("inspector"));
    assert!(ws.capture_layout().floating.is_empty());

    assert!(ws.toggle_pane("inspector"));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);
    let restored = ws.capture_layout().floating;
    assert_eq!(restored.len(), 1);
    assert!((restored[0].x - 300.0).abs() <= 1.0);
    assert!((restored[0].y - 220.0).abs() <= 1.0);
    assert!((restored[0].width - 380.0).abs() <= 1.0);
    assert!((restored[0].height - 300.0).abs() <= 1.0);

    // Tab group order preservation & redock reuse from floating.
    assert!(ws.redock_floating_pane("inspector"));
    assert!(ws.dock_pane_to("console", DockSide::Center, Some("scene"), 0.5));
    assert!(ws.dock_pane_to("inspector", DockSide::Center, Some("scene"), 0.5));
    let tabs_before = find_tab_group(ws.layout_state().root.as_ref(), "scene")
        .expect("tab group")
        .pane_ids
        .clone();
    assert_eq!(tabs_before, vec!["scene", "console", "inspector"]);

    // Hide middle tab ("console"), then re-show -> restores original index in tab strip!
    assert!(ws.set_pane_visible("console", false));
    assert!(ws.set_pane_visible("console", true));
    let tabs_after = find_tab_group(ws.layout_state().root.as_ref(), "scene")
        .expect("tab group after toggle")
        .pane_ids
        .clone();
    assert_eq!(tabs_after, vec!["scene", "console", "inspector"]);

    // Float "console" then redock via redock_floating_pane -> reuses remembered tab group!
    assert!(ws.float_pane("console", None));
    assert!(ws.redock_floating_pane("console"));
    let tabs_redocked = find_tab_group(ws.layout_state().root.as_ref(), "scene")
        .expect("tab group after redock")
        .pane_ids
        .clone();
    assert!(tabs_redocked.iter().any(|id| id == "console"));
}

#[test]
fn nested_panes_and_json_roundtrip_preserve_tabs_floats_visibility_and_remembered_placements() {
    // C#: DockWorkspaceTests.Save_and_Load_Json_and_File_roundtrip_all_positions_tabs_floats_and_visibility
    // + DockLayoutSerializerTests.Hidl_round_trip_preserves_nested_dock_data_and_leaves_json_wire_format_available (JSON path)
    let mut ws1 = create_sample_workspace(1280.0, 820.0);
    let mut outline = DockPane::new("scene.tools: \u{00e9}");
    outline.default_side = DockSide::Bottom;
    ws1.register_pane(outline).expect("register unicode pane");
    ws1.dock_pane_to("console", DockSide::Center, Some("scene"), 0.5);
    ws1.dock_pane_to(
        "scene.tools: \u{00e9}",
        DockSide::Bottom,
        Some("scene"),
        0.4,
    );
    ws1.focus_pane("console");
    ws1.float_pane("inspector", Some(Rect::new(520.0, 180.0, 360.0, 320.0)));
    ws1.set_pane_visible("inspector", false);

    let json = ws1.save_layout_json().expect("serialize json");

    let mut ws2 = create_sample_workspace(1280.0, 820.0);
    let mut outline2 = DockPane::new("scene.tools: \u{00e9}");
    outline2.default_side = DockSide::Bottom;
    ws2.register_pane(outline2).expect("register unicode pane");
    assert!(ws2.load_layout_json(&json));
    ws2.arrange(Rect::new(0.0, 0.0, 1280.0, 820.0), HEADER_H, SPLITTER_SIZE);

    assert!(!ws2.is_pane_visible("inspector"));
    assert!(ws2.is_pane_visible("scene"));
    assert!(ws2.is_pane_visible("console"));
    assert!(ws2.is_pane_visible("scene.tools: \u{00e9}"));

    let merged = find_tab_group(ws2.layout_state().root.as_ref(), "scene").expect("merged group");
    assert_eq!(merged.pane_ids, vec!["scene", "console"]);
    assert_eq!(merged.active_pane_id.as_deref(), Some("console"));

    // Re-showing "inspector" on loaded workspace uses RememberedPlacements from JSON!
    ws2.set_pane_visible("inspector", true);
    ws2.arrange(Rect::new(0.0, 0.0, 1280.0, 820.0), HEADER_H, SPLITTER_SIZE);
    let after_show = ws2.capture_layout();
    assert_eq!(after_show.floating.len(), 1);
    assert_eq!(after_show.floating[0].pane_id, "inspector");
    assert!((after_show.floating[0].x - 520.0).abs() <= 1.0);
    assert!((after_show.floating[0].y - 180.0).abs() <= 1.0);
    assert!((body_of(&ws2, "inspector").width - 360.0).abs() <= 1.0);

    // DockLayoutState JSON roundtrip preserves nested split + externalZones.
    let raw_state = DockLayoutState {
        version: DockLayoutState::CURRENT_VERSION,
        root: Some(DockLayoutNode::Split(DockSplitNode {
            orientation: DockSplitOrientation::Vertical,
            ratio: 0.34375,
            first: Box::new(DockLayoutNode::Tabs(DockTabGroupNode {
                pane_ids: Vec::new(),
                active_pane_id: None,
                is_center_slot: true,
            })),
            second: Box::new(DockLayoutNode::Tabs(DockTabGroupNode {
                pane_ids: vec!["scene.tools: \u{00e9}".into()],
                active_pane_id: Some("scene.tools: \u{00e9}".into()),
                is_center_slot: false,
            })),
        })),
        floating: vec![DockFloatingState {
            pane_id: "inspector".into(),
            x: -28.5,
            y: 52.0,
            width: 230.0,
            height: 180.0,
        }],
        ..Default::default()
    };
    let wire = raw_state.to_json().expect("serialize DockLayoutState");
    let decoded = DockLayoutState::from_json(&wire).expect("deserialize DockLayoutState");
    assert_eq!(decoded, raw_state);
}

#[test]
fn load_layout_handles_corrupt_json_unknown_panes_new_panes_and_clamps_floats() {
    // C#: DockWorkspaceTests.LoadLayout_handles_corrupt_json_unknown_panes_new_panes_clamps_floats_and_resets
    let mut ws = create_sample_workspace(1000.0, 700.0);

    assert!(!ws.load_layout_json("{not valid json!!!"));
    assert!(!ws.load_layout_json("null"));

    let mut timeline = DockPane::new("timeline");
    timeline.default_side = DockSide::Right;
    timeline.default_ratio = 0.20;
    ws.register_pane(timeline).expect("register timeline");

    let raw = r#"{
      "version": 1,
      "root": {
        "type": "split",
        "orientation": "horizontal",
        "ratio": 0.25,
        "first": { "type": "tabs", "isCenterSlot": false, "paneIds": ["scene", "ghost_pane"], "activePaneId": "ghost_pane" },
        "second": { "type": "tabs", "isCenterSlot": true, "paneIds": [] }
      },
      "floating": [
        { "paneId": "ghost_float", "x": 100, "y": 100, "width": 300, "height": 200 },
        { "paneId": "inspector", "x": 5000, "y": -500, "width": 320, "height": 240 }
      ],
      "visibility": {
        "scene": true,
        "inspector": true,
        "ghost_pane": true
      },
      "rememberedPlacements": {}
    }"#;

    assert!(ws.load_layout_json(raw));
    ws.arrange(Rect::new(0.0, 0.0, 1000.0, 700.0), HEADER_H, SPLITTER_SIZE);

    let loaded = ws.capture_layout();
    assert!(find_tab_group(loaded.root.as_ref(), "ghost_pane").is_none());
    assert_eq!(loaded.floating.len(), 1);
    assert_eq!(loaded.floating[0].pane_id, "inspector");
    assert!(
        loaded.floating[0].x >= 0.0 && loaded.floating[0].x <= 1000.0 - loaded.floating[0].width
    );
    assert!(
        loaded.floating[0].y >= 0.0 && loaded.floating[0].y <= 700.0 - loaded.floating[0].height
    );
    assert!(ws.is_pane_visible("timeline"));
    assert!(find_tab_group(loaded.root.as_ref(), "timeline").is_some());
}

#[test]
fn floating_window_supports_resize_grip_and_z_order_bring_to_front() {
    // C#: DockWorkspaceTests.Floating_window_supports_resize_grip_drag_close_button_and_z_order_bring_to_front
    let mut ws = create_sample_workspace(1200.0, 800.0);

    ws.float_pane("scene", Some(Rect::new(100.0, 200.0, 320.0, 260.0)));
    ws.float_pane("inspector", Some(Rect::new(180.0, 220.0, 340.0, 280.0)));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);

    // Topmost floating window is "inspector". Clicking "scene" visible exposed title brings it to front.
    let exposed_scene_title = Vec2::new(130.0, 214.0);
    let hit = ws.hit_test(exposed_scene_title);
    assert!(matches!(hit, DockHit::FloatingTitle { .. }));
    ws.pointer_down(exposed_scene_title);
    ws.pointer_up(exposed_scene_title);
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);

    let z_order = ws.capture_layout();
    assert_eq!(
        z_order.floating.last().map(|f| f.pane_id.as_str()),
        Some("scene")
    );

    // Resize "scene" from its grip rect cleanly.
    let grip = ws
        .arranged_floating()
        .iter()
        .find(|f| f.pane_id == "scene")
        .expect("scene floating")
        .grip_rect
        .center();
    ws.pointer_down(grip);
    ws.pointer_drag(grip + Vec2::new(60.0, 40.0));
    ws.pointer_up(grip + Vec2::new(60.0, 40.0));
    ws.arrange(Rect::new(0.0, 0.0, 1200.0, 800.0), HEADER_H, SPLITTER_SIZE);

    let resized = ws
        .capture_layout()
        .floating
        .into_iter()
        .find(|f| f.pane_id == "scene")
        .expect("resized scene");
    assert!(resized.width >= 320.0);
}

#[test]
fn external_dock_zone_state_roundtrip_and_release() {
    // C#: DockWorkspaceTests.External_dock_zone_drag_out_drag_between_drag_back_in_visibility_json_roundtrip_and_reset_all_work
    let mut ws = create_sample_workspace(1200.0, 800.0);

    // DockDropTarget::external helper constructs an external drop target cleanly.
    let ext_preview =
        DockDropTarget::external("right_rail".into(), Rect::new(1260.0, 80.0, 220.0, 680.0));
    assert_eq!(ext_preview.zone, DockDropZone::ExternalZone);
    assert_eq!(ext_preview.external_zone_id.as_deref(), Some("right_rail"));

    // Invalid pane/zone id rejects cleanly.
    assert!(!ws.dock_pane_to_external_zone("inspector", ""));
    assert!(!ws.dock_pane_to_external_zone("missing_pane", "right_rail"));
    assert!(!ws.is_externally_docked("inspector"));

    // External zone docking removes pane from internal tree while preserving layout visibility & JSON.
    assert!(ws.dock_pane_to_external_zone("inspector", "right_rail"));
    assert!(ws.is_externally_docked("inspector"));
    assert_eq!(ws.external_zone("inspector"), Some("right_rail"));
    assert!(find_tab_group(ws.capture_layout().root.as_ref(), "inspector").is_none());

    // Drag between external zones.
    assert!(ws.dock_pane_to_external_zone("inspector", "bottom_drawer"));
    assert_eq!(ws.external_zone("inspector"), Some("bottom_drawer"));

    let json = ws.save_layout_json().expect("save json with externalZones");
    assert!(json.contains("\"externalZones\""));

    let mut fresh = create_sample_workspace(1200.0, 800.0);
    assert!(fresh.load_layout_json(&json));
    assert!(fresh.is_externally_docked("inspector"));
    assert_eq!(fresh.external_zone("inspector"), Some("bottom_drawer"));

    // Releasing external pane restores it back into docked tree.
    assert!(fresh.release_external_pane("inspector"));
    assert!(!fresh.is_externally_docked("inspector"));
    assert_eq!(fresh.external_zone("inspector"), None);
    assert!(find_tab_group(fresh.capture_layout().root.as_ref(), "inspector").is_some());
}
