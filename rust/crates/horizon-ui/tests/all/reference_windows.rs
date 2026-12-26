//! Behavioral reference tests for Horizon compositor, window focus/layers/tabs,
//! and actual `DockHost` UI/forwarding/external-zone integration.
//!
//! C# reference sources:
//! - `horizon/Horizon.Tests/UI/UIFocusRestoreTests.cs`
//! - `horizon/Horizon.Tests/UI/Pass3CompositorAndLayoutTests.cs`
//! - `horizon/Horizon.Tests/UI/SettingsWindowTests.cs`
//! - `horizon/Horizon.Tests/UI/AppleTabsAndTitleBarTests.cs`
//! - `horizon/Horizon.Tests/UI/DockWorkspaceTests.cs`
//!
//! Known public API gaps intentionally NOT stubbed (awaiting production implementation):
//! - `SettingsWindowTests.The_window_minimum_and_title_stay_inside_a_smaller_viewport` /
//!   `A_title_drag_can_cross_the_viewport_edge_and_stays_there_after_release` viewport-clamped
//!   `WindowPanel` min-size clamping requires compositor-level window placement support.

use std::cell::Cell;
use std::rc::Rc;

use glam::{Vec2, vec2};
use horizon_core::{Origin, Rect};
use horizon_docking::DockPane;
use horizon_graphics::Font;
use horizon_input::{InputEvent, InputState, Key, Modifiers, MouseButton, Phase, Scroll};
use horizon_layout::{Fill, Style};
use horizon_ui::compositor::UiCompositor;
use horizon_ui::controls::{Button, TextBox};
use horizon_ui::dialogs::Dialog;
use horizon_ui::dock_widget::{DockHost, DockPaneView};
use horizon_ui::panels::{Panel, ScrollPanel, TabPanel, WindowPanel, window_action};
use horizon_ui::{Action, Cursor, EventCtx, Paint, Ui, Widget};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

struct ProbeWidget {
    clipboard_on_press: Option<String>,
    cursor_shape: Option<Cursor>,
    last_key: Rc<Cell<Option<Key>>>,
    gestures: Rc<Cell<u32>>,
    scrolls: Rc<Cell<u32>>,
    focused_seen: Rc<Cell<bool>>,
    captures: bool,
}

impl ProbeWidget {
    fn new(
        last_key: Rc<Cell<Option<Key>>>,
        gestures: Rc<Cell<u32>>,
        scrolls: Rc<Cell<u32>>,
        focused_seen: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            clipboard_on_press: None,
            cursor_shape: Some(Cursor::Text),
            last_key,
            gestures,
            scrolls,
            focused_seen,
            captures: false,
        }
    }
}

impl Widget for ProbeWidget {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, _ctx: &mut Paint<'_>) {}

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.cursor_shape
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &horizon_input::Event) {
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down && p.button == MouseButton::Left => {
                ctx.focus();
                if self.captures {
                    ctx.capture();
                }
                if let Some(text) = &self.clipboard_on_press {
                    ctx.copy_text(text.clone());
                }
                ctx.emit(Action::Pressed);
                ctx.redraw_after(0.25);
                ctx.consume();
            }
            InputEvent::Pointer(p) if p.phase == Phase::Up => {
                ctx.release();
                ctx.consume();
            }
            InputEvent::Key {
                key, down: true, ..
            } => {
                self.last_key.set(Some(*key));
                ctx.consume();
            }
            InputEvent::Scroll(_) => {
                self.scrolls.set(self.scrolls.get() + 1);
                ctx.consume();
            }
            InputEvent::Magnify(_) | InputEvent::Rotate(_) | InputEvent::Swipe(_) => {
                self.gestures.set(self.gestures.get() + 1);
                ctx.consume();
            }
            InputEvent::Focus(gained) => {
                self.focused_seen.set(*gained);
            }
            _ => {}
        }
    }
}

fn push_click(input: &mut InputState, pos: Vec2) {
    input.push_at(0.0, InputEvent::mouse(MouseButton::Left, true, pos));
    input.push_at(0.01, InputEvent::mouse(MouseButton::Left, false, pos));
}

#[test]
fn a_dialog_does_not_restore_focus_to_a_hidden_control() {
    // C#: UIFocusRestoreTests.A_dialog_does_not_restore_focus_to_a_hidden_control
    let mut compositor = UiCompositor::new();
    let module_id = compositor.create_module();
    let (prev_id, dialog_id) = {
        let module = compositor.module_mut(module_id).expect("module");
        let prev = module.ui.add(Button::new("Previous"));
        module.ui.set_style(
            prev,
            Style {
                size: vec2(120.0, 36.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        module.ui.set_focus(Some(prev));
        let dlg = module.ui.add(Dialog::info("Question", "Confirm change"));
        module.ui.set_modal(dlg, true);
        (prev, dlg)
    };

    let input = InputState::default();
    compositor.update(&input, SCREEN, DT);

    {
        let module = compositor.module_mut(module_id).expect("module");
        assert_eq!(module.ui.focused(), Some(dialog_id));
        module.ui.set_visible(prev_id, false);
        module.ui.set_modal(dialog_id, false);
        module.ui.remove(dialog_id);
    }

    compositor.update(&input, SCREEN, DT);
    let module = compositor.module(module_id).expect("module");
    assert_ne!(module.ui.focused(), Some(prev_id));
    assert_eq!(compositor.focus_owner(), None);
}

#[test]
fn removing_hiding_or_disabling_clears_focus_hover_and_capture_across_compositor() {
    // C#: Pass3CompositorAndLayoutTests.Removing_a_module_clears_focus_hover_pressed_and_middle_scroll_state
    // + Hiding_disabling_or_detaching_a_component_clears_focus_hover_and_pressed
    // The C# case has a root text box. Also exercise a scrollable parent,
    // which remains a valid hover target once its child is hidden.
    for nested in [false, true] {
        let mut compositor = UiCompositor::new();
        let module_id = compositor.create_module();
        let (box_id, backdrop) = {
            let module = compositor.module_mut(module_id).expect("module");
            let backdrop = nested.then(|| {
                let scroll = module.ui.add(ScrollPanel::new());
                module.ui.set_style(
                    scroll,
                    Style {
                        size: vec2(300.0, 200.0),
                        anchor: Origin::TopLeft,
                        pivot: Some(Origin::TopLeft),
                        ..Default::default()
                    },
                );
                scroll
            });
            let input_box = match backdrop {
                Some(parent) => module.ui.add_child(parent, TextBox::new("initial")),
                None => module.ui.add(TextBox::new("initial")),
            };
            module.ui.set_style(
                input_box,
                Style {
                    size: vec2(200.0, 36.0),
                    ..Default::default()
                },
            );
            (input_box, backdrop)
        };

        let mut input = InputState::default();
        compositor.update(&input, SCREEN, DT);
        let m = compositor.module(module_id).unwrap();
        let center = m.ui.bounds(box_id).unwrap().center();
        assert_eq!(m.ui.hit_test(center), Some(box_id));
        let box_center = m.to_screen(center);
        input.push_at(0.0, InputEvent::mouse(MouseButton::Left, true, box_center));
        compositor.update(&input, SCREEN, DT);
        assert_eq!(compositor.focus_owner(), Some(module_id));
        assert_eq!(compositor.pointer_owner(), Some(module_id));
        assert_eq!(
            compositor.module(module_id).expect("module").ui.focused(),
            Some(box_id)
        );

        // 1. Hiding widget clears focus & pointer state.
        compositor
            .module_mut(module_id)
            .expect("module")
            .ui
            .set_visible(box_id, false);
        input.end_frame();
        compositor.update(&input, SCREEN, DT);
        assert_eq!(compositor.focus_owner(), None);
        let ui = &compositor.module(module_id).expect("module").ui;
        assert_eq!(ui.hovered(), backdrop);
        assert_eq!(ui.captured(), None);
        assert_eq!(ui.hit_test(center), backdrop);

        // 2. Disabling widget clears focus & hover.
        compositor
            .module_mut(module_id)
            .expect("module")
            .ui
            .set_visible(box_id, true);
        input.push_at(0.02, InputEvent::mouse(MouseButton::Left, true, box_center));
        compositor.update(&input, SCREEN, DT);
        assert_eq!(compositor.focus_owner(), Some(module_id));

        compositor
            .module_mut(module_id)
            .expect("module")
            .ui
            .set_enabled(box_id, false);
        input.end_frame();
        compositor.update(&input, SCREEN, DT);
        assert_eq!(compositor.focus_owner(), None);

        // 3. Removing module clears compositor pointer/focus ownership.
        compositor
            .module_mut(module_id)
            .expect("module")
            .ui
            .set_enabled(box_id, true);
        input.push_at(0.03, InputEvent::mouse(MouseButton::Left, true, box_center));
        compositor.update(&input, SCREEN, DT);
        assert_eq!(compositor.focus_owner(), Some(module_id));

        assert!(compositor.remove_module(module_id).is_some());
        assert_eq!(compositor.focus_owner(), None);
        assert_eq!(compositor.pointer_owner(), None);
        assert!(!compositor.is_pointer_over_ui());
    }
}

#[test]
fn hidden_layers_and_active_tabs_manage_visibility_and_clear_hidden_tab_focus() {
    // C#: Pass3CompositorAndLayoutTests.Switching_tab_panel_page_clears_focus_hover_and_press_on_hidden_tab
    // + layer visibility coordination in UiModule.
    let mut compositor = UiCompositor::new();
    let module_id = compositor.create_module();
    let (tabs_id, page1_id, page2_id, box1_id, overlay_btn_id) = {
        let m = compositor.module_mut(module_id).expect("module");
        let tabs = m.ui.add(TabPanel::new().with_tabs(["One", "Two"]));
        m.ui.set_style(
            tabs,
            Style {
                size: vec2(400.0, 300.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        let page1 = m.ui.add_child(tabs, Panel::new());
        m.ui.set_style(
            page1,
            Style {
                fill: Fill::Both,
                ..Default::default()
            },
        );
        let page2 = m.ui.add_child(tabs, Panel::new());
        m.ui.set_style(
            page2,
            Style {
                fill: Fill::Both,
                ..Default::default()
            },
        );
        let box1 = m.ui.add_child(page1, TextBox::new("tab-one"));
        m.ui.set_style(
            box1,
            Style {
                position: vec2(12.0, 44.0),
                size: vec2(180.0, 36.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        let _box2 = m.ui.add_child(page2, TextBox::new("tab-two"));
        let overlay = m.ui.add(Button::new("HUD"));
        m.set_layer(overlay, "hud");
        m.set_layer(tabs, "panels");
        (tabs, page1, page2, box1, overlay)
    };

    let mut input = InputState::default();
    compositor.update(&input, SCREEN, DT);
    assert!(
        compositor
            .module(module_id)
            .expect("m")
            .ui
            .is_visible(page1_id)
    );
    assert!(
        !compositor
            .module(module_id)
            .expect("m")
            .ui
            .is_visible(page2_id)
    );

    let m = compositor.module(module_id).unwrap();
    let center = m.ui.bounds(box1_id).unwrap().center();
    assert_eq!(m.ui.hit_test(center), Some(box1_id));
    let box1_center = m.to_screen(center);
    input.push_at(0.0, InputEvent::mouse(MouseButton::Left, true, box1_center));
    compositor.update(&input, SCREEN, DT);
    assert_eq!(
        compositor.module(module_id).expect("m").ui.focused(),
        Some(box1_id)
    );

    // Switch active tab to page 2 -> hides page 1 and clears focus on tab 1's TextBox.
    {
        let m = compositor.module_mut(module_id).expect("m");
        assert!(m.ui.get_mut::<TabPanel>(tabs_id).expect("tabs").select(1));
    }
    input.end_frame();
    compositor.update(&input, SCREEN, DT);
    {
        let m = compositor.module(module_id).expect("m");
        assert!(!m.ui.is_visible(page1_id));
        assert!(m.ui.is_visible(page2_id));
        assert_eq!(m.ui.focused(), None);
    }

    // Hide "hud" layer independently; toggling tab back does not force hud visible while hidden.
    {
        let m = compositor.module_mut(module_id).expect("m");
        m.set_layer_visible("hud", false);
        assert!(m.is_layer_hidden("hud"));
        assert!(m.ui.get_mut::<TabPanel>(tabs_id).expect("tabs").select(0));
    }
    compositor.update(&input, SCREEN, DT);
    {
        let m = compositor.module_mut(module_id).expect("m");
        assert!(m.ui.is_visible(page1_id));
        assert!(!m.ui.is_visible(overlay_btn_id));
        m.show_all_layers();
    }
    compositor.update(&input, SCREEN, DT);
    assert!(
        compositor
            .module(module_id)
            .expect("m")
            .ui
            .is_visible(overlay_btn_id)
    );
}

#[test]
fn window_panel_actions_maximize_refit_minimize_and_restore_order() {
    // C#: SettingsWindowTests.Title_actions_sit_left_of_the_x_in_the_order_given_and_a_click_on_one_presses_it
    // + UIModule window z-order, maximize refit, minimize/restore.
    let mut compositor = UiCompositor::new();
    let module_id = compositor.create_module();
    let (win_a, win_b, cmd_count) = {
        let m = compositor.module_mut(module_id).expect("m");
        let mut panel_a = WindowPanel::new("Settings").with_minimize().with_maximize();
        panel_a.add_title_action('J', "Open settings JSON", 101);
        panel_a.add_title_action('K', "Keyboard shortcuts", 102);
        assert_eq!(panel_a.title_actions().len(), 2);

        let a = m.ui.add(panel_a);
        m.ui.set_style(
            a,
            Style {
                position: vec2(40.0, 50.0),
                size: vec2(320.0, 220.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        let b = m.ui.add(WindowPanel::new("Second"));
        m.ui.set_style(
            b,
            Style {
                position: vec2(120.0, 90.0),
                size: vec2(260.0, 180.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        (a, b, 0u32)
    };
    let _ = cmd_count;

    let mut input = InputState::default();
    compositor.update(&input, SCREEN, DT);

    // Check title actions order: first left of second, both left of minimize/maximize/close.
    let (first_r, second_r, min_r, max_r, close_r) = {
        let m = compositor.module(module_id).expect("m");
        let bounds = m.ui.bounds(win_a).expect("win_a bounds");
        let w = m.ui.get::<WindowPanel>(win_a).expect("win_a");
        (
            w.action_bounds(bounds, 0),
            w.action_bounds(bounds, 1),
            w.minimize_bounds(bounds),
            w.maximize_bounds(bounds),
            w.close_bounds(bounds),
        )
    };
    assert!(first_r.right() <= second_r.x + 0.5);
    assert!(second_r.right() <= min_r.x + 0.5);
    assert!(min_r.right() <= max_r.x + 0.5);
    assert!(max_r.right() <= close_r.x + 0.5);

    // Bring win_a to front and click second title action -> emits Action::Command(102).
    {
        let m = compositor.module_mut(module_id).expect("m");
        m.bring_to_front(win_a);
        assert!(m.ui.z(win_a) > m.ui.z(win_b));
    }
    push_click(&mut input, second_r.center());
    compositor.update(&input, SCREEN, DT);
    let actions = compositor.drain_actions();
    assert!(
        actions
            .iter()
            .any(|(_, w, a)| *w == win_a && *a == Action::Command(102))
    );

    // Press first title action and release outside -> must NOT fire Command(101).
    input.end_frame();
    input.push_at(
        0.02,
        InputEvent::mouse(MouseButton::Left, true, first_r.center()),
    );
    input.push_at(
        0.03,
        InputEvent::mouse(
            MouseButton::Left,
            false,
            close_r.center() + vec2(0.0, 120.0),
        ),
    );
    compositor.update(&input, SCREEN, DT);
    let cancel_actions = compositor.drain_actions();
    assert!(
        !cancel_actions
            .iter()
            .any(|(_, _, a)| *a == Action::Command(101))
    );

    // Click maximize button -> maximizes win_a to SCREEN, refits when screen grows, then restores.
    input.end_frame();
    push_click(&mut input, max_r.center());
    compositor.update(&input, SCREEN, DT);
    let maximized_bounds = compositor
        .module(module_id)
        .expect("m")
        .ui
        .bounds(win_a)
        .expect("maximized bounds");
    assert!((maximized_bounds.width - SCREEN.width).abs() <= 1.0);
    assert!((maximized_bounds.height - SCREEN.height).abs() <= 1.0);

    let wider = Rect::new(0.0, 0.0, 1024.0, 768.0);
    input.end_frame();
    compositor.update(&input, wider, DT);
    let refit_bounds = compositor
        .module(module_id)
        .expect("m")
        .ui
        .bounds(win_a)
        .expect("refit bounds");
    assert!((refit_bounds.width - wider.width).abs() <= 1.0);
    assert!((refit_bounds.height - wider.height).abs() <= 1.0);

    // Restore from maximized back to original 320x220 geometry.
    let max_r_after = {
        let m = compositor.module(module_id).expect("m");
        m.ui.get::<WindowPanel>(win_a)
            .expect("win_a")
            .maximize_bounds(refit_bounds)
    };
    push_click(&mut input, max_r_after.center());
    compositor.update(&input, wider, DT);
    let restored_bounds = compositor
        .module(module_id)
        .expect("m")
        .ui
        .bounds(win_a)
        .expect("restored bounds");
    assert!((restored_bounds.width - 320.0).abs() <= 1.0);
    assert!((restored_bounds.height - 220.0).abs() <= 1.0);

    // Minimize and restore through UiModule.
    let min_r_now = {
        let m = compositor.module(module_id).expect("m");
        m.ui.get::<WindowPanel>(win_a)
            .expect("win_a")
            .minimize_bounds(restored_bounds)
    };
    input.end_frame();
    push_click(&mut input, min_r_now.center());
    compositor.update(&input, wider, DT);
    {
        let m = compositor.module(module_id).expect("m");
        assert!(!m.ui.is_visible(win_a));
        assert!(m.minimized_windows().contains(&win_a));
    }
    compositor
        .module_mut(module_id)
        .expect("m")
        .restore_window(win_a);
    assert!(
        compositor
            .module(module_id)
            .expect("m")
            .minimized_windows()
            .is_empty()
    );
    let _ = window_action::MAXIMIZE;
}

#[test]
fn dock_host_embedded_ui_forwards_actions_clipboard_keys_gestures_focus_capture_and_external_zones()
{
    // C#: DockWorkspaceTests external zone + nested pane forwarding contract against actual DockHost Widget.
    let mut ui = Ui::new();
    let mut dock = DockHost::new();
    dock.workspace_mut().set_has_center_slot(true);
    dock.set_zone_bounds("right_rail", Rect::new(860.0, 20.0, 180.0, 560.0));

    let mut left_pane = DockPane::new("left");
    left_pane.default_side = horizon_docking::DockSide::Left;
    left_pane.default_ratio = 0.35;
    dock.register_pane(left_pane, DockPaneView::new("left", "Tools"))
        .expect("register left");

    let mut right_pane = DockPane::new("right");
    right_pane.default_side = horizon_docking::DockSide::Right;
    right_pane.default_ratio = 0.35;
    dock.register_pane(right_pane, DockPaneView::new("right", "Nested"))
        .expect("register right");

    let last_key = Rc::new(Cell::new(None));
    let gestures = Rc::new(Cell::new(0));
    let scrolls = Rc::new(Cell::new(0));
    let focused_seen = Rc::new(Cell::new(false));
    let mut probe = ProbeWidget::new(
        last_key.clone(),
        gestures.clone(),
        scrolls.clone(),
        focused_seen.clone(),
    );
    probe.clipboard_on_press = Some("copied-from-pane".into());
    probe.captures = true;

    {
        let left_ui = dock.pane_ui_mut("left");
        let id = left_ui.add(probe);
        left_ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Default::default()
            },
        );
    }

    // Nested DockHost inside "right" pane Ui!
    let nested_last_key = Rc::new(Cell::new(None));
    let nested_gestures = Rc::new(Cell::new(0));
    let nested_scrolls = Rc::new(Cell::new(0));
    let nested_focused = Rc::new(Cell::new(false));
    {
        let right_ui = dock.pane_ui_mut("right");
        let mut inner_dock = DockHost::new();
        inner_dock
            .register_pane(
                DockPane::new("inner_leaf"),
                DockPaneView::new("inner_leaf", "Leaf"),
            )
            .expect("register nested");
        let inner_probe = ProbeWidget::new(
            nested_last_key.clone(),
            nested_gestures.clone(),
            nested_scrolls.clone(),
            nested_focused.clone(),
        );
        let leaf_ui = inner_dock.pane_ui_mut("inner_leaf");
        let leaf_id = leaf_ui.add(inner_probe);
        leaf_ui.set_style(
            leaf_id,
            Style {
                fill: Fill::Both,
                ..Default::default()
            },
        );
        let inner_dock_id = right_ui.add(inner_dock);
        right_ui.set_style(
            inner_dock_id,
            Style {
                fill: Fill::Both,
                ..Default::default()
            },
        );
    }

    let dock_id = ui.add(dock);
    ui.set_style(
        dock_id,
        Style {
            size: vec2(800.0, 600.0),
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            ..Default::default()
        },
    );

    let mut input = InputState::default();
    ui.update(&input, SCREEN, DT);

    let (left_body, left_header, right_body) = {
        let d = ui.get::<DockHost>(dock_id).expect("dock");
        (
            d.pane_content_bounds("left").expect("left body"),
            d.pane_header_bounds("left").expect("left header"),
            d.pane_content_bounds("right").expect("right body"),
        )
    };

    // 1. Plain mouse move into external zone must NOT activate external drag overlay on hover.
    input.push_at(0.01, InputEvent::moved(vec2(920.0, 200.0)));
    ui.update(&input, SCREEN, DT);
    assert_eq!(
        ui.get::<DockHost>(dock_id)
            .expect("dock")
            .overlay_bounds(SCREEN, SCREEN),
        None
    );

    // 2. Click inside "left" pane body -> focuses, activates, captures, copies clipboard, sets delayed redraw!
    input.end_frame();
    input.push_at(
        0.02,
        InputEvent::mouse(MouseButton::Left, true, left_body.center()),
    );
    ui.update(&input, SCREEN, DT);
    assert_eq!(ui.take_clipboard().as_deref(), Some("copied-from-pane"));
    assert!(ui.redraw_after_seconds().is_some());
    let actions: Vec<_> = ui.drain_actions().collect();
    assert!(actions.iter().any(|(_, a)| matches!(a, Action::Pressed)));
    assert!(
        actions
            .iter()
            .any(|(_, a)| matches!(a, Action::Custom(s) if s == "dock.activate:left"))
    );

    // Child cursor verification (gap: DockHost Widget::cursor does not propagate inner cursor yet).
    assert_eq!(
        ui.get::<DockHost>(dock_id)
            .expect("dock")
            .ensure_pane_ui("left")
            .cursor(),
        Cursor::Text
    );

    // 3. Key, scroll, and gesture forwarding while captured -> even outside body bounds!
    input.end_frame();
    input.push_at(0.03, InputEvent::moved(vec2(750.0, 550.0)));
    input.push_at(0.04, InputEvent::key(Key::K, true));
    input.push_at(0.05, InputEvent::Scroll(Scroll::lines(vec2(0.0, 1.0))));
    input.push_at(0.06, InputEvent::Magnify(0.25));
    ui.update(&input, SCREEN, DT);
    assert_eq!(last_key.get(), Some(Key::K));
    assert_eq!(scrolls.get(), 1);
    assert_eq!(gestures.get(), 1);

    // Window Focus(false) blurs active pane & releases capture.
    input.end_frame();
    input.push_at(0.07, InputEvent::Focus(false));
    ui.update(&input, SCREEN, DT);
    assert!(!focused_seen.get());

    // 4. Nested pane forwarding inside "right" pane.
    input.end_frame();
    input.push_at(0.08, InputEvent::Focus(true));
    push_click(&mut input, right_body.center() + vec2(0.0, 16.0));
    input.push_at(0.09, InputEvent::key(Key::N, true));
    ui.update(&input, SCREEN, DT);
    assert_eq!(nested_last_key.get(), Some(Key::N));

    // 5. Real drag from "left" header into external zone expands overlay_bounds and docks externally!
    input.end_frame();
    input.push_at(
        0.10,
        InputEvent::mouse(MouseButton::Left, true, left_header.center()),
    );
    input.push_at(
        0.11,
        InputEvent::moved(left_header.center() + vec2(12.0, 0.0)),
    );
    input.push_at(0.12, InputEvent::moved(vec2(920.0, 200.0)));
    ui.update(&input, SCREEN, DT);
    let overlay = ui
        .get::<DockHost>(dock_id)
        .expect("dock")
        .overlay_bounds(SCREEN, SCREEN)
        .expect("drag overlay covers external zone");
    assert!(overlay.right() >= 1040.0);

    input.end_frame();
    input.push_at(
        0.13,
        InputEvent::mouse(MouseButton::Left, false, vec2(920.0, 200.0)),
    );
    ui.update(&input, SCREEN, DT);

    {
        let d = ui.get::<DockHost>(dock_id).expect("dock");
        assert!(d.is_externally_docked("left"));
        assert_eq!(d.external_zone("left").as_deref(), Some("right_rail"));
        assert!(d.release_external_pane("left"));
        assert!(!d.is_externally_docked("left"));
    }

    // Touch unused field suppression in ProbeWidget if any compiler lint checks fire.
    let _ = Modifiers::default();
}

#[test]
fn scaled_modules_are_hit_at_their_current_physical_bounds_on_first_press_and_refit() {
    let mut compositor = UiCompositor::new();
    let id = compositor.create_module();
    let module = compositor.module_mut(id).unwrap();
    module.scale = vec2(1.25, 0.8);
    module.position = vec2(-120., 12.);
    let button = module.ui.add(Button::new("Scaled"));
    module.ui.set_style(
        button,
        Style {
            size: vec2(80., 32.),
            ..Default::default()
        },
    );
    let mut input = InputState::default();
    for screen in [SCREEN, Rect::new(0., 0., 1200., 840.)] {
        let point = screen.center() + vec2(-120., 12.);
        input.end_frame();
        push_click(&mut input, point);
        compositor.update(&input, screen, DT);
        let m = compositor.module(id).unwrap();
        let local = m.ui.bounds(button).unwrap().center();
        assert!(m.to_screen(local).distance(point) < 0.01);
        assert_eq!(m.ui.hit_test(m.to_local(point)), Some(button));
        assert!(
            compositor
                .drain_actions()
                .iter()
                .any(|(owner, w, a)| *owner == id && *w == button && *a == Action::Pressed)
        );
    }
}
