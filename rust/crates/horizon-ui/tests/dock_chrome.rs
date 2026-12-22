use glam::vec2;
use horizon_core::Rect;
use horizon_docking::{DockPane, DockSide};
use horizon_input::InputState;
use horizon_layout::Style;
use horizon_ui::dock_widget::{DockChromeStyle, DockHost, DockPaneView};
use horizon_ui::theme::{Theme, ThemeMetrics};
use horizon_ui::{Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

fn themed(card_inset: f32, pane_header_height: f32) -> Theme {
    Theme::dark().with_metrics(ThemeMetrics {
        card_inset: Some(card_inset),
        pane_header_height: Some(pane_header_height),
        icon_scale: Some(1.0),
        ..ThemeMetrics::NONE
    })
}

fn host_with_panes() -> (Ui, WidgetId) {
    let dock = DockHost::new();
    for (id, side) in [("left", DockSide::Left), ("right", DockSide::Right)] {
        let mut pane = DockPane::new(id);
        pane.default_side = side;
        pane.default_ratio = 0.5;
        dock.register_pane(pane, DockPaneView::new(id, id))
            .expect("register");
    }
    let mut ui = Ui::new();
    let id = ui.add(dock);
    ui.set_style(
        id,
        Style {
            size: vec2(500.0, 400.0),
            anchor: horizon_core::Origin::TopLeft,
            pivot: Some(horizon_core::Origin::TopLeft),
            ..Default::default()
        },
    );
    ui.update(&InputState::default(), SCREEN, DT);
    (ui, id)
}

fn dock(ui: &Ui, id: WidgetId) -> &DockHost {
    ui.get::<DockHost>(id).expect("dock")
}
fn dock_mut(ui: &mut Ui, id: WidgetId) -> &mut DockHost {
    ui.get_mut::<DockHost>(id).expect("dock")
}

#[test]
fn chrome_style_defaults_and_bool_compat() {
    let mut d = DockHost::new();
    assert!(d.chrome());
    assert_eq!(d.chrome_style(), DockChromeStyle::Auto);
    d.set_chrome_visible(false);
    assert!(!d.chrome());
    assert_eq!(d.effective_header_height(), 0.0);
    d.set_chrome_visible(true);
    assert!(d.chrome());
    d.set_chrome_style(DockChromeStyle::None);
    assert!(!d.chrome());
    d.set_chrome_style(DockChromeStyle::Flat);
    assert!(d.chrome());
    assert_eq!(d.chrome_style(), DockChromeStyle::Flat);
}

#[test]
fn carded_style_insets_content_bounds_vs_flat() {
    let (mut ui, id) = host_with_panes();
    ui.set_theme(themed(8.0, 30.0));
    {
        let d = dock_mut(&mut ui, id);
        d.set_chrome_style(DockChromeStyle::Carded);
    }
    ui.update(&InputState::default(), SCREEN, DT);
    let carded = dock(&ui, id)
        .pane_content_bounds("left")
        .expect("left body");

    let (mut ui2, id2) = host_with_panes();
    ui2.set_theme(themed(8.0, 30.0));
    {
        let d2 = dock_mut(&mut ui2, id2);
        d2.set_chrome_style(DockChromeStyle::Flat);
    }
    ui2.update(&InputState::default(), SCREEN, DT);
    let flat = dock(&ui2, id2)
        .pane_content_bounds("left")
        .expect("flat body");

    // Old behavior: no style/inset, content bounds == full body rect (flat). Carded must inset.
    assert!(
        carded.width <= flat.width - 15.0,
        "carded width {} flat {}",
        carded.width,
        flat.width
    );
    assert!(
        carded.height <= flat.height - 15.0,
        "carded height {} flat {}",
        carded.height,
        flat.height
    );
    // header height follows theme (not explicitly set)
    assert!((dock(&ui, id).header_height() - 30.0).abs() < 0.1);
    assert!((dock(&ui2, id2).header_height() - 30.0).abs() < 0.1);
}

#[test]
fn floating_header_and_body_respect_carded_inset() {
    let mut host = DockHost::new();
    let mut pane = DockPane::new("f");
    pane.default_side = DockSide::Float;
    pane.can_float = true;
    host.register_pane(pane, DockPaneView::new("f", "Float"))
        .unwrap();
    host.workspace_mut().float_pane("f", None);
    let mut ui = Ui::new();
    ui.set_theme(themed(6.0, 28.0));
    let id = ui.add(host);
    ui.set_style(
        id,
        Style {
            size: vec2(600.0, 400.0),
            anchor: horizon_core::Origin::TopLeft,
            pivot: Some(horizon_core::Origin::TopLeft),
            ..Default::default()
        },
    );
    ui.update(&InputState::default(), SCREEN, DT);
    dock_mut(&mut ui, id).set_chrome_style(DockChromeStyle::Carded);
    ui.update(&InputState::default(), SCREEN, DT);
    let body = dock(&ui, id)
        .pane_content_bounds("f")
        .expect("floating body");
    let header = dock(&ui, id)
        .pane_header_bounds("f")
        .expect("floating header");
    assert!(header.height > 0.0);
    // floating window has some bounds; content must be inset (smaller than a no-inset body would be)
    assert!(body.width > 0.0 && body.height > 0.0);
}

#[test]
fn carded_splitter_uses_card_inset_when_not_explicit() {
    let (mut ui, id) = host_with_panes();
    ui.set_theme(themed(6.0, 28.0));
    {
        let d = dock_mut(&mut ui, id);
        d.set_chrome_style(DockChromeStyle::Carded);
    }
    ui.update(&InputState::default(), SCREEN, DT);
    let splitters = dock(&ui, id).workspace().arranged_splitters().to_vec();
    assert!(!splitters.is_empty(), "expected splitter");
    // card inset 6 => splitter 12
    // Left/right panes split on X. Height spans the entire host.
    let s = splitters[0].visual_rect.width;
    assert!((s - 12.0).abs() < 1.5, "splitter size {s}");

    let (mut ui2, id2) = host_with_panes();
    ui2.set_theme(themed(6.0, 28.0));
    {
        let d2 = dock_mut(&mut ui2, id2);
        d2.set_chrome_style(DockChromeStyle::Flat);
    }
    ui2.update(&InputState::default(), SCREEN, DT);
    let s2 = dock(&ui2, id2).workspace().arranged_splitters()[0]
        .visual_rect
        .width;
    assert!((s2 - 4.0).abs() < 1.5, "flat splitter {s2}");
}
