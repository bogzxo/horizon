//! Integrated focus, gesture continuity, exit transparency, and resize regressions
//! referencing C# `HorizonUIUpstreamFixesTests`, `AppleSpringsAndSheetsTests`, and
//! `AppleTabsAndTitleBarTests`.
//!
//! Runs with default features and without optional features (`terminal-hidl` not required).

use std::cell::Cell;
use std::rc::Rc;

use glam::{Vec2, vec2};
use horizon_core::{Origin, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, Key, MouseButton, Phase, Pointer, PointerKind};
use horizon_layout::Style;
use horizon_ui::compositor::UiCompositor;
use horizon_ui::containers::{VirtualStackSource, VirtualStackWidget};
use horizon_ui::controls::{Button, CheckBox, TextBox};
use horizon_ui::dialogs::Dialog;
use horizon_ui::panels::{Panel, TitleBar, WindowPanel};
use horizon_ui::{
    Action, Appearance, EventCtx, Paint, RESIZE_ENDED, RESIZED, ResizeEdges, Ui, Widget,
};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

struct FocusSpy {
    focus_events: Rc<Cell<Vec<bool>>>,
    pressed_count: Rc<Cell<u32>>,
    cancelled_count: Rc<Cell<u32>>,
}

impl FocusSpy {
    fn new(
        focus_events: Rc<Cell<Vec<bool>>>,
        pressed_count: Rc<Cell<u32>>,
        cancelled_count: Rc<Cell<u32>>,
    ) -> Self {
        Self {
            focus_events,
            pressed_count,
            cancelled_count,
        }
    }
}

impl Widget for FocusSpy {
    fn focusable(&self) -> bool {
        true
    }
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        vec2(120.0, 32.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        ctx.canvas.fill_rect(ctx.bounds, ctx.theme.surface);
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &horizon_input::Event) {
        match &event.event {
            InputEvent::Focus(gained) => {
                let mut v = self.focus_events.take();
                v.push(*gained);
                self.focus_events.set(v);
            }
            InputEvent::Pointer(p) => match p.phase {
                Phase::Down => {
                    ctx.focus();
                    ctx.capture();
                    ctx.consume();
                }
                Phase::Up => {
                    let count = self.pressed_count.get() + 1;
                    self.pressed_count.set(count);
                    ctx.release();
                    ctx.emit(Action::Pressed);
                    ctx.consume();
                }
                Phase::Cancel => {
                    self.cancelled_count.set(self.cancelled_count.get() + 1);
                    ctx.release();
                    ctx.consume();
                }
                Phase::Move => {}
            },
            _ => {}
        }
    }
}

/// The setting is one for the whole program, and the tests of this file run beside each other.
static MOTION: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct MotionGuard {
    before: (Appearance, bool),
    _alone: std::sync::MutexGuard<'static, ()>,
}
impl MotionGuard {
    fn enter(ui: &mut Ui, reduce_motion: bool) -> Self {
        let alone = MOTION.lock().unwrap_or_else(|e| e.into_inner());
        let prev = Appearance::current();
        let prev_policy = horizon_tween::MotionPolicy::reduced_motion();
        publish(
            ui,
            Appearance {
                reduce_motion,
                ..prev
            },
        );
        horizon_tween::MotionPolicy::set_reduced_motion(reduce_motion);
        Self { before: (prev, prev_policy), _alone: alone }
    }
}
impl Drop for MotionGuard {
    fn drop(&mut self) {
        self.before.0.publish_for_test();
        horizon_tween::MotionPolicy::set_reduced_motion(self.before.1);
    }
}

trait PublishCompat {
    fn publish_for_test(&self);
}
impl PublishCompat for Appearance {
    fn publish_for_test(&self) {
        publish(&mut Ui::new(), *self);
    }
}

/// A `Ui` only passes on what is new to it, and what another one said before it does not know.
fn publish(ui: &mut Ui, appearance: Appearance) {
    ui.set_appearance(Appearance {
        reduce_motion: !appearance.reduce_motion,
        ..appearance
    });
    ui.set_appearance(appearance);
}

fn send_tab(ui: &mut Ui, shift: bool) {
    let mut input = InputState::default();
    if shift {
        input.modifiers.shift = true;
    }
    input.push(InputEvent::key(Key::Tab, true));
    ui.update(&input, SCREEN, 0.0);
}

fn send_mouse(ui: &mut Ui, phase: Phase, pos: Vec2) {
    let mut input = InputState::default();
    input.mouse = pos;
    input.push(InputEvent::Pointer(Pointer::mouse(
        phase,
        pos,
        MouseButton::Left,
    )));
    ui.update(&input, SCREEN, DT);
}

fn send_touch(ui: &mut Ui, phase: Phase, pos: Vec2, id: u64) {
    let mut input = InputState::default();
    input.mouse = pos;
    input.push(InputEvent::Pointer(Pointer {
        kind: PointerKind::Touch,
        id,
        phase,
        position: pos,
        button: MouseButton::Left,
        pressure: 1.0,
        tilt: Vec2::ZERO,
        eraser: false,
    }));
    ui.update(&input, SCREEN, DT);
}

// C# AppleSpringsAndSheetsTests.WindowPanel_motion_is_interruptible_without_snapping_on_reopen
#[test]
fn window_exit_transparency_interrupt_disables_leaving_subtree_and_respects_reduced_motion() {
    let mut ui = Ui::new();
    let _motion = MotionGuard::enter(&mut ui, false);
    let win = ui.add(WindowPanel::new("Tools").with_entrance());
    ui.set_style(
        win,
        Style {
            anchor: Origin::TopLeft,
            size: vec2(320.0, 220.0),
            ..Style::default()
        },
    );
    let child = ui.add_child(win, Button::new("Run"));
    ui.set_style(
        child,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(20.0, 60.0),
            size: vec2(120.0, 32.0),
            ..Style::default()
        },
    );

    // Settle entrance.
    for _ in 0..60 {
        ui.update(&InputState::default(), SCREEN, DT);
    }
    assert_eq!(ui.get::<WindowPanel>(win).unwrap().presence(), 1.0);
    let hit_point = ui.bounds(child).unwrap().center();
    assert_eq!(ui.hit_test(hit_point), Some(child));

    // Focus child, then begin closing.
    ui.set_keyboard_focus(Some(child));
    assert_eq!(ui.focused(), Some(child));
    ui.get_mut::<WindowPanel>(win).unwrap().close();
    assert!(ui.get::<WindowPanel>(win).unwrap().is_leaving());

    ui.update(&InputState::default(), SCREEN, DT);
    ui.update(&InputState::default(), SCREEN, DT);
    let mid_presence = ui.get::<WindowPanel>(win).unwrap().presence();
    assert!(
        mid_presence > 0.05 && mid_presence < 0.95,
        "expected intermediate exit opacity, got {mid_presence}"
    );
    // Leaving window must not accept hits on descendants.
    assert_ne!(ui.hit_test(hit_point), Some(child));

    // Interrupt close mid-flight by reopening: opacity must not snap back to 0.
    ui.get_mut::<WindowPanel>(win).unwrap().open();
    assert!(!ui.get::<WindowPanel>(win).unwrap().is_leaving());
    assert!(
        (ui.get::<WindowPanel>(win).unwrap().presence() - mid_presence).abs() < 0.001,
        "reopening mid-close must preserve opacity"
    );

    for _ in 0..60 {
        ui.update(&InputState::default(), SCREEN, DT);
    }
    assert!(ui.get::<WindowPanel>(win).unwrap().is_open());
    assert!((ui.get::<WindowPanel>(win).unwrap().presence() - 1.0).abs() < 0.001);
    assert_eq!(ui.hit_test(hit_point), Some(child));

    // Reduced motion snaps close/open immediately.
    drop(_motion);
    let _reduced = MotionGuard::enter(&mut ui, true);
    ui.get_mut::<WindowPanel>(win).unwrap().close();
    assert_eq!(ui.get::<WindowPanel>(win).unwrap().presence(), 0.0);
    assert!(!ui.get::<WindowPanel>(win).unwrap().is_leaving());
    ui.get_mut::<WindowPanel>(win).unwrap().open();
    assert_eq!(ui.get::<WindowPanel>(win).unwrap().presence(), 1.0);

    ui.draw(&mut Canvas::new(), 1.0);
}

// C# HorizonUIUpstreamFixesTests / AppleTabsAndTitleBarTests nested Tab & inactive-surface focus leave.
#[test]
fn nested_layout_tab_navigation_and_focus_leave_on_inactive_surface() {
    let mut ui = Ui::new();
    let prev = ui.add(Button::new("Prev"));
    ui.set_style(
        prev,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(0.0, 0.0),
            size: vec2(100.0, 32.0),
            ..Style::default()
        },
    );

    let outer = ui.add(Panel::new());
    ui.set_style(
        outer,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(0.0, 44.0),
            size: vec2(360.0, 220.0),
            ..Style::default()
        },
    );
    let inner = ui.add_child(outer, Panel::new());
    ui.set_style(
        inner,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(10.0, 10.0),
            size: vec2(340.0, 200.0),
            ..Style::default()
        },
    );

    let focus_events = Rc::new(Cell::new(Vec::<bool>::new()));
    let pressed = Rc::new(Cell::new(0u32));
    let cancelled = Rc::new(Cell::new(0u32));
    let focus_events_c = focus_events.clone();
    let pressed_c = pressed.clone();
    let cancelled_c = cancelled.clone();
    let source = VirtualStackSource::new(move |i| {
        if i == 0 {
            Box::new(FocusSpy::new(
                focus_events_c.clone(),
                pressed_c.clone(),
                cancelled_c.clone(),
            ))
        } else {
            Box::new(CheckBox::new(format!("Option {i}")))
        }
    });
    let mut stack = VirtualStackWidget::new(2, source);
    stack.estimate = 32.0;
    let stack_id = ui.add_child(inner, stack);
    ui.set_style(
        stack_id,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(0.0, 0.0),
            size: vec2(300.0, 100.0),
            ..Style::default()
        },
    );

    let next = ui.add(Button::new("Next"));
    ui.set_style(
        next,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(0.0, 280.0),
            size: vec2(100.0, 32.0),
            ..Style::default()
        },
    );

    ui.update(&InputState::default(), SCREEN, 0.0);
    ui.set_keyboard_focus(Some(prev));

    // Forward Tab enters nested VirtualStackWidget row 0 -> row 1 -> exits to Next.
    send_tab(&mut ui, false);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(0)
    );

    send_tab(&mut ui, false);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(1)
    );
    assert!(
        focus_events.take().contains(&false),
        "row 0 should receive Focus(false) on Tab step"
    );

    send_tab(&mut ui, false);
    assert_eq!(ui.focused(), Some(next));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        None
    );

    // Reverse Shift+Tab returns into nested stack row 1 -> row 0.
    send_tab(&mut ui, true);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(1)
    );

    send_tab(&mut ui, true);
    assert_eq!(ui.focused(), Some(stack_id));
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        Some(0)
    );

    // Disabling the enclosing outer Panel (inactive surface) drops focus and notifies Focus(false).
    ui.set_enabled(outer, false);
    ui.update(&InputState::default(), SCREEN, 0.0);
    assert_eq!(ui.focused(), None);
    assert_eq!(
        ui.get::<VirtualStackWidget>(stack_id)
            .unwrap()
            .focused_row(),
        None
    );
    assert!(
        focus_events.take().contains(&false),
        "disabling enclosing surface must emit Focus(false) to focused row"
    );
}

#[test]
fn press_release_cancel_and_touch_continuity_in_nested_panel_and_stack() {
    let mut ui = Ui::new();
    let host = ui.add(Panel::new());
    ui.set_style(
        host,
        Style {
            anchor: Origin::TopLeft,
            size: vec2(320.0, 200.0),
            ..Style::default()
        },
    );

    let focus_events = Rc::new(Cell::new(Vec::<bool>::new()));
    let pressed = Rc::new(Cell::new(0u32));
    let cancelled = Rc::new(Cell::new(0u32));
    let spy = ui.add_child(
        host,
        FocusSpy::new(focus_events.clone(), pressed.clone(), cancelled.clone()),
    );
    ui.set_style(
        spy,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(20.0, 20.0),
            size: vec2(120.0, 32.0),
            ..Style::default()
        },
    );
    ui.update(&InputState::default(), SCREEN, 0.0);
    let center = ui.bounds(spy).unwrap().center();

    // Mouse press + release fires Pressed once and focuses the control.
    send_mouse(&mut ui, Phase::Down, center);
    assert_eq!(ui.captured(), Some(spy));
    assert_eq!(ui.focused(), Some(spy));
    send_mouse(&mut ui, Phase::Up, center);
    assert_eq!(ui.captured(), None);
    assert_eq!(pressed.get(), 1);
    assert_eq!(cancelled.get(), 0);
    assert_eq!(
        ui.drain_actions()
            .filter(|(id, a)| *id == spy && matches!(a, Action::Pressed))
            .count(),
        1
    );

    // Cancelled pointer releases capture without firing Pressed.
    send_mouse(&mut ui, Phase::Down, center);
    assert_eq!(ui.captured(), Some(spy));
    send_mouse(&mut ui, Phase::Cancel, center);
    assert_eq!(ui.captured(), None);
    assert_eq!(pressed.get(), 1);
    assert_eq!(cancelled.get(), 1);

    // Touch tap inside nested panel also completes press/release cleanly.
    send_touch(&mut ui, Phase::Down, center, 7);
    assert_eq!(ui.captured(), Some(spy));
    send_touch(&mut ui, Phase::Up, center, 7);
    assert_eq!(ui.captured(), None);
    assert_eq!(pressed.get(), 2);
}

#[test]
fn control_resize_preserves_nested_child_focus_and_emits_resize_ended_once() {
    let mut ui = Ui::new();
    let panel = ui.add(Panel::new());
    let style = ui.style_mut(panel).unwrap();
    style.anchor = Origin::TopLeft;
    style.size = vec2(240.0, 160.0);
    style.min = vec2(160.0, 100.0);
    style.max = vec2(400.0, 320.0);

    let child = ui.add_child(panel, Button::new("Inside"));
    ui.style_mut(child).unwrap().anchor = Origin::TopLeft;
    ui.style_mut(child).unwrap().position = vec2(12.0, 12.0);
    ui.update(&InputState::default(), SCREEN, 0.0);
    ui.set_keyboard_focus(Some(child));
    assert_eq!(ui.focused(), Some(child));

    assert!(ui.begin_resize(
        panel,
        ResizeEdges::RIGHT | ResizeEdges::BOTTOM,
        vec2(240.0, 160.0)
    ));
    assert!(ui.drag_resize(panel, vec2(315.0, 225.0), 8.0));
    assert_eq!(ui.style(panel).unwrap().size, vec2(312.0, 224.0));
    assert!(ui.drag_resize(panel, vec2(600.0, 600.0), 8.0));
    assert_eq!(ui.style(panel).unwrap().size, vec2(400.0, 320.0));
    assert!(ui.end_resize(panel));
    assert!(!ui.end_resize(panel));

    assert_eq!(ui.focused(), Some(child));
    let events: Vec<_> = ui
        .drain_actions()
        .filter_map(|(id, a)| match a {
            Action::Custom(s) if id == panel => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(events, [RESIZED, RESIZED, RESIZE_ENDED]);
}

// C# AppleSpringsAndSheetsTests.UIDialog_ShowSheet_sets_top_anchor_and_positions_under_title_bar
// and UIDialog_Shake_oscillates_and_settles_back_to_zero
#[test]
fn modal_sheet_under_title_bar_shakes_and_restores_focus_on_close() {
    let mut compositor = UiCompositor::new();
    let main = compositor.create_module();
    let editor_btn = {
        let ui = &mut compositor.module_mut(main).unwrap().ui;
        let _bar = ui.add(TitleBar::new("Editor"));
        ui.add(Button::new("Edit"))
    };
    compositor
        .module_mut(main)
        .unwrap()
        .ui
        .set_focus(Some(editor_btn));

    let sheet_mod = compositor.create_module();
    // To the end, since a test beside this one may ask for less motion.
    let _motion = MotionGuard::enter(&mut compositor.module_mut(sheet_mod).unwrap().ui, false);
    let sheet_id = {
        let ui = &mut compositor.module_mut(sheet_mod).unwrap().ui;
        let sheet =
            Dialog::sheet("Save changes", "Unsaved edits.", vec![]).with_top_bar_height(36.0);
        let id = ui.add(sheet);
        ui.set_modal(id, true);
        ui.get_mut::<Dialog>(id).unwrap().shake();
        id
    };

    compositor.update(&InputState::default(), SCREEN, DT);
    assert_eq!(compositor.module(main).unwrap().ui.focused(), None);
    {
        let dlg = compositor
            .module(sheet_mod)
            .unwrap()
            .ui
            .get::<Dialog>(sheet_id)
            .unwrap();
        let card = dlg.card_rect(&Font::default(), SCREEN);
        assert!(
            (card.y - 36.0).abs() < 0.5,
            "sheet should sit under 36px title bar, got {}",
            card.y
        );
        assert!(
            dlg.shake_offset_x().abs() > 0.1,
            "shake should displace sheet card"
        );
    }

    for _ in 0..45 {
        compositor.update(&InputState::default(), SCREEN, DT);
    }
    assert_eq!(
        compositor
            .module(sheet_mod)
            .unwrap()
            .ui
            .get::<Dialog>(sheet_id)
            .unwrap()
            .shake_offset_x(),
        0.0
    );

    // Disabling the modal sheet module restores focus to the original editor button.
    compositor.module_mut(sheet_mod).unwrap().enabled = false;
    compositor.update(&InputState::default(), SCREEN, DT);
    assert_eq!(
        compositor.module(main).unwrap().ui.focused(),
        Some(editor_btn)
    );
}

struct LeavesFocusSurface;
impl Widget for LeavesFocusSurface {
    fn leaves_focus(&self) -> bool {
        true
    }
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        ctx.canvas.fill_rect(ctx.bounds, ctx.theme.surface);
    }
}

// C# UICompositor.PreservesFocus / TitleBar.LeavesFocus / Panel.PreserveFocus
#[test]
fn leaves_focus_and_preserve_focus_keep_active_editor_typing_across_mouse_and_touch() {
    let mut ui = Ui::new();
    let editor = ui.add(TextBox::new(""));
    ui.set_style(
        editor,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(10.0, 120.0),
            size: vec2(260.0, 36.0),
            ..Style::default()
        },
    );

    // 1. TitleBar with runtime preserve_focus override (pending panels.rs TitleBar::leaves_focus handoff).
    let bar = ui.add(TitleBar::new("Workspace"));
    ui.set_style(
        bar,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(0.0, 0.0),
            size: vec2(800.0, 36.0),
            ..Style::default()
        },
    );
    ui.set_preserve_focus(bar, true);

    // 2. Nested Panel with preserve_focus containing a Button.
    let toolbar = ui.add(Panel::new());
    ui.set_style(
        toolbar,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(10.0, 46.0),
            size: vec2(320.0, 56.0),
            ..Style::default()
        },
    );
    ui.set_preserve_focus(toolbar, true);
    let inner_panel = ui.add_child(toolbar, Panel::new());
    ui.set_style(
        inner_panel,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(8.0, 8.0),
            size: vec2(280.0, 40.0),
            ..Style::default()
        },
    );
    let tool_btn = ui.add_child(inner_panel, Button::new("Bold"));
    ui.set_style(
        tool_btn,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(4.0, 4.0),
            size: vec2(100.0, 32.0),
            ..Style::default()
        },
    );

    // 3. Widget::leaves_focus() trait-level surface containing a Button.
    let trait_bar = ui.add(LeavesFocusSurface);
    ui.set_style(
        trait_bar,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(360.0, 46.0),
            size: vec2(160.0, 56.0),
            ..Style::default()
        },
    );
    let trait_btn = ui.add_child(trait_bar, Button::new("Italic"));
    ui.set_style(
        trait_btn,
        Style {
            anchor: Origin::TopLeft,
            position: vec2(8.0, 8.0),
            size: vec2(100.0, 32.0),
            ..Style::default()
        },
    );

    ui.update(&InputState::default(), SCREEN, 0.0);
    assert!(ui.preserves_focus(bar));
    assert!(ui.preserves_focus(tool_btn));
    assert!(ui.preserves_focus(trait_btn));
    assert!(!ui.preserves_focus(editor));

    // Focus editor via mouse press.
    let editor_pt = ui.bounds(editor).unwrap().center();
    send_mouse(&mut ui, Phase::Down, editor_pt);
    send_mouse(&mut ui, Phase::Up, editor_pt);
    assert_eq!(ui.focused(), Some(editor));

    // Click TitleBar -> editor keeps focus.
    let bar_pt = ui.bounds(bar).unwrap().center();
    send_mouse(&mut ui, Phase::Down, bar_pt);
    send_mouse(&mut ui, Phase::Up, bar_pt);
    assert_eq!(ui.focused(), Some(editor));

    // Mouse click Button nested inside preserve_focus Panel -> button fires Pressed, editor keeps focus.
    let tool_pt = ui.bounds(tool_btn).unwrap().center();
    send_mouse(&mut ui, Phase::Down, tool_pt);
    send_mouse(&mut ui, Phase::Up, tool_pt);
    assert_eq!(ui.focused(), Some(editor));
    assert_eq!(
        ui.drain_actions()
            .filter(|(id, a)| *id == tool_btn && matches!(a, Action::Pressed))
            .count(),
        1
    );

    // Touch tap Button nested inside preserve_focus Panel -> button fires Pressed, editor keeps focus.
    send_touch(&mut ui, Phase::Down, tool_pt, 11);
    send_touch(&mut ui, Phase::Up, tool_pt, 11);
    assert_eq!(ui.focused(), Some(editor));
    assert_eq!(
        ui.drain_actions()
            .filter(|(id, a)| *id == tool_btn && matches!(a, Action::Pressed))
            .count(),
        1
    );

    // Click Button inside Widget::leaves_focus() surface -> button fires Pressed, editor keeps focus.
    let trait_pt = ui.bounds(trait_btn).unwrap().center();
    send_mouse(&mut ui, Phase::Down, trait_pt);
    send_mouse(&mut ui, Phase::Up, trait_pt);
    assert_eq!(ui.focused(), Some(editor));
    assert_eq!(
        ui.drain_actions()
            .filter(|(id, a)| *id == trait_btn && matches!(a, Action::Pressed))
            .count(),
        1
    );

    // Typed text still routes to the active editor.
    let mut typing = InputState::default();
    typing.push(InputEvent::Text("hi".into()));
    ui.update(&typing, SCREEN, DT);
    assert_eq!(ui.get::<TextBox>(editor).unwrap().text(), "hi");

    // Disabling preserve_focus allows the nested button to take focus normally.
    ui.set_preserve_focus(toolbar, false);
    assert!(!ui.preserves_focus(tool_btn));
    send_mouse(&mut ui, Phase::Down, tool_pt);
    send_mouse(&mut ui, Phase::Up, tool_pt);
    assert_eq!(ui.focused(), Some(tool_btn));

    // Clicking empty background outside any preserve_focus surface clears focus.
    send_mouse(&mut ui, Phase::Down, vec2(750.0, 550.0));
    send_mouse(&mut ui, Phase::Up, vec2(750.0, 550.0));
    assert_eq!(ui.focused(), None);
}
