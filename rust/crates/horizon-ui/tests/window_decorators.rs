use glam::Vec2;
use horizon_core::{Color, Origin, Rect};
use horizon_docking::{DockPane, DockSide};
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_layout::Style;
use horizon_ui::dock_widget::{DockChromeStyle, DockHost, DockPaneView};
use horizon_ui::layout_script::LayoutStyled;
use horizon_ui::panels::{Panel, WindowPanel};
use horizon_ui::skin::SkinnedSurface;
use horizon_ui::theme::ThemeMetrics;
use horizon_ui::{Action, Appearance, Theme, Ui, Widget};
use std::{cell::Cell, rc::Rc};

const SCREEN: Rect = Rect::new(0., 0., 800., 600.);
fn box_style() -> Style {
    Style {
        anchor: Origin::TopLeft,
        pivot: Some(Origin::TopLeft),
        size: Vec2::new(420., 320.),
        ..Default::default()
    }
}
fn point(ui: &mut Ui, phase: Phase, at: Vec2, button: MouseButton) {
    let mut input = InputState::default();
    input.push(InputEvent::Pointer(Pointer::mouse(phase, at, button)));
    ui.update(&input, SCREEN, 0.016);
}

#[test]
fn wrapped_release_without_move_and_authored_action_survive_reduced_motion() {
    type Wrapped = LayoutStyled<SkinnedSurface<WindowPanel>>;
    let mut ui = Ui::new();
    ui.set_window_actions(true);
    struct Restore<'a>(&'a mut Ui, Appearance, bool);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            self.0.set_appearance(self.1);
            horizon_tween::MotionPolicy::set_reduced_motion(self.2);
        }
    }
    let old = Appearance::current();
    let guard = Restore(&mut ui, old, horizon_tween::MotionPolicy::reduced_motion());
    let ui = &mut *guard.0;
    ui.set_appearance(Appearance {
        reduce_motion: true,
        ..old
    });
    let mut w = WindowPanel::new("File").with_entrance();
    w.add_title_action('+', "@add", 913);
    let id = ui.add(LayoutStyled::new(SkinnedSurface::new("window", w)));
    ui.set_style(id, box_style());
    ui.update(&InputState::default(), SCREEN, 0.016);
    let start = ui.bounds(id).unwrap();
    let down = start.min() + Vec2::new(60., 12.);
    let delta = Vec2::new(31., 14.);
    point(ui, Phase::Down, down, MouseButton::Left);
    assert_eq!(ui.captured(), Some(id));
    point(ui, Phase::Up, down + delta, MouseButton::Left);
    assert_eq!(ui.captured(), None);
    ui.draw(&mut Canvas::new(), 1.);
    let moved = ui.bounds(id).unwrap();
    assert_eq!(moved.min(), start.min() + delta);
    let window = ui.get::<Wrapped>(id).unwrap().window_panel().unwrap();
    assert_eq!(window.presence(), 1.);
    let action = window.action_bounds(moved, 0).center();
    let close = window.close_bounds(moved).center();
    point(ui, Phase::Down, action, MouseButton::Left);
    point(ui, Phase::Up, action, MouseButton::Left);
    assert_eq!(
        ui.drain_actions()
            .filter(|(who, a)| *who == id && matches!(a, Action::Command(913)))
            .count(),
        1
    );
    point(ui, Phase::Down, close, MouseButton::Left);
    point(ui, Phase::Up, close, MouseButton::Left);
    assert!(ui.captured().is_none());
    assert!(!ui.is_shown(id));
}

#[test]
fn auto_dock_uses_same_body_for_events_layout_and_paint_after_ancestor_change() {
    let mut ui = Ui::new();
    let theme = |radius| {
        Theme::dark().with_metrics(ThemeMetrics {
            corner_radius: Some(radius),
            card_inset: Some(6.),
            ..ThemeMetrics::NONE
        })
    };
    ui.set_theme(theme(8.));
    let host = ui.add(LayoutStyled::new(Panel::new()));
    ui.set_style(host, box_style());
    let dock = DockHost::new();
    for (name, side) in [("left", DockSide::Left), ("right", DockSide::Right)] {
        let mut pane = DockPane::new(name);
        pane.default_side = side;
        pane.default_ratio = 0.5;
        dock.register_pane(pane, DockPaneView::new(name, name))
            .unwrap();
    }
    let painted = Rc::new(Cell::new(None));
    let hit = Rc::new(Cell::new(None));
    let out = painted.clone();
    dock.set_pane_painter("left", move |_, _, body| out.set(Some(body)));
    let event_out = hit.clone();
    dock.set_pane_event_handler("left", move |_, e, _, body| {
        if matches!(&e.event, InputEvent::Pointer(p) if p.phase == Phase::Down) {
            event_out.set(Some(body));
        }
        true
    });
    let id = ui.add_child(host, SkinnedSurface::new("panel", dock));
    ui.set_style(id, box_style());
    let mut edge = Vec2::ZERO;
    for expected in [
        DockChromeStyle::Carded,
        DockChromeStyle::Embedded,
        DockChromeStyle::Flat,
    ] {
        match expected {
            DockChromeStyle::Embedded => {
                ui.get_mut::<LayoutStyled<Panel>>(host)
                    .unwrap()
                    .inner_mut()
                    .color = Some(Color::WHITE)
            }
            DockChromeStyle::Flat => ui.set_theme(theme(0.)),
            _ => {}
        }
        ui.update(&InputState::default(), SCREEN, 0.016);
        let dock = ui.get::<SkinnedSurface<DockHost>>(id).unwrap().inner();
        assert_eq!(dock.effective_chrome_style(), expected);
        let body = dock.pane_content_bounds("left").unwrap();
        let gap = dock.workspace().arranged_splitters()[0].visual_rect.width;
        let carded = expected == DockChromeStyle::Carded;
        assert_eq!(gap, if carded { 12. } else { 4. });
        if carded {
            edge = Vec2::new(body.x - 2., body.center().y);
        }
        ui.draw(&mut Canvas::new(), 1.);
        assert_eq!(painted.take(), Some(body));
        hit.set(None);
        point(&mut ui, Phase::Down, edge, MouseButton::Right);
        assert_eq!(hit.take(), (!carded).then_some(body));
        point(&mut ui, Phase::Up, edge, MouseButton::Right);
        point(&mut ui, Phase::Down, body.center(), MouseButton::Right);
        assert_eq!(hit.take(), Some(body));
        point(&mut ui, Phase::Up, body.center(), MouseButton::Right);
    }
}
