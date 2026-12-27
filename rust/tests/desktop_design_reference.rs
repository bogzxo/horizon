//! Headless layout and widget-contract checks for the four 2D desktop reference apps.
//!
//! Guards the C# sample contracts owned by the desktop apps (`hello_desktop_app`,
//! `acrylic_bank`, `sales_dashboard`, `system_monitor`) without launching a window or GPU.

use horizon::ui::Ui;
use horizon::ui::choices::{ListBox, TabItem, TabStrip};
use horizon::ui::controls::{Button, Label, ProgressBar};
use horizon::ui::display::codicon_char;
use horizon::ui::layout_script::LayoutStyled;
use horizon::ui::lists::TabStripView;
use horizon::ui::look::Variant;
use horizon::ui::panels::TitleBar;
use horizon::ui::skin::SkinPack;

const FLAT_SKIN: &str = include_str!("../../Horizon/Assets/uix/flat/skin.hor");
const HELLO_LAYOUT: &str = include_str!("../../samples/HelloDesktopApp/Assets/notes.layout.hor");
const BANK_LAYOUT: &str = include_str!("../../samples/AcrylicBank/Assets/ui/bank.layout.hor");
const SALES_LAYOUT: &str = include_str!("../../samples/SalesDashboard/Assets/ui/dashboard.layout.hor");
const MONITOR_LAYOUT: &str = include_str!("../../samples/SystemMonitor/Assets/ui/monitor.layout.hor");

fn load_with_flat_skin(source: &str) -> Ui {
    let mut ui = Ui::new();
    ui.set_skin(Some(SkinPack::from_hidl(FLAT_SKIN).expect("flat skin")));
    ui.load_layout(source).expect("layout loads");
    ui
}

#[test]
fn title_bar_icons_resolve_via_shared_codicons_for_all_four_apps() {
    for (source, name, expected_icon) in [
        (HELLO_LAYOUT, "title", "notebook"),
        (BANK_LAYOUT, "title_bar", "briefcase"),
        (SALES_LAYOUT, "title_bar", "graph"),
        (MONITOR_LAYOUT, "title_bar", "pulse"),
    ] {
        let ui = load_with_flat_skin(source);
        let id = ui.find(name).expect("title bar present");
        let bar = ui.get::<TitleBar>(id).expect("TitleBar widget");
        let expected_glyph = codicon_char(expected_icon).expect("known codicon");
        assert_eq!(
            bar.icon,
            expected_glyph.to_string(),
            "{name} should resolve icon `{expected_icon}`"
        );
        assert!(bar.icon_room() > 0.0, "{name} should reserve icon space");
    }
}

#[test]
fn bank_layout_uses_selected_state_not_primary_for_nav_and_filters() {
    let ui = load_with_flat_skin(BANK_LAYOUT);
    assert!(ui.get::<Button>(ui.find("nav_overview").unwrap()).unwrap().selected());
    assert!(ui.get::<Button>(ui.find("nav_overview").unwrap()).unwrap().is_flat());
    assert!(ui.get::<Button>(ui.find("filter_all").unwrap()).unwrap().selected());
    assert!(ui.get::<Button>(ui.find("filter_all").unwrap()).unwrap().is_flat());
    for id in [
        "nav_overview",
        "nav_accounts",
        "nav_vault",
        "nav_transfers",
        "nav_statements",
        "btn_acrylic",
        "btn_mica",
        "btn_solid",
        "filter_all",
        "filter_cred",
        "filter_deb",
        "filter_pend",
    ] {
        let btn = ui.get::<Button>(ui.find(id).unwrap()).unwrap();
        assert!(btn.is_flat(), "{id} should use flat button style from bank.layout.hor");
    }
    for id in ["btn_acrylic", "btn_mica", "btn_solid"] {
        let btn = ui.get::<Button>(ui.find(id).unwrap()).unwrap();
        assert!(btn.is_flat() && !btn.selected(), "{id} should be neutral");
    }
    let send = ui.get::<Button>(ui.find("send_btn").unwrap()).unwrap();
    assert_eq!(send.variant(), Variant::Primary);
}

#[test]
fn non_closable_tab_strip_rejects_close_and_keeps_three_dashboard_tabs() {
    let mut strip = TabStrip::new(
        ["Executive Overview", "Pipeline Deals", "Regional Targets"]
            .into_iter()
            .enumerate()
            .map(|(i, label)| TabItem::new(format!("tab-{i}"), label).with_closable(false))
            .collect(),
    );
    strip.set_active(0);
    let view = TabStripView::new(strip);
    assert_eq!(view.strip.tabs().len(), 3);
    for tab in view.strip.tabs() {
        assert!(!tab.closable);
    }
    let mut copy = view.strip.clone();
    assert_eq!(copy.close_tab(0), None);
    assert_eq!(copy.tabs().len(), 3);
}

#[test]
fn sales_and_hello_layouts_expose_required_label_meter_and_list_widgets() {
    let hello = load_with_flat_skin(HELLO_LAYOUT);
    let heading = hello.find("heading").expect("heading");
    assert!(
        hello.get::<Label>(heading).is_some()
            || hello.get::<LayoutStyled<Label>>(heading).is_some()
    );
    let tasks = hello
        .get::<ListBox<String>>(hello.find("tasks").expect("tasks"))
        .expect("ListBox");
    assert_eq!(tasks.items().len(), 3);

    let sales = load_with_flat_skin(SALES_LAYOUT);
    assert!(sales.find("mix_stack").is_some());
    for name in ["mix_title", "ch_lbl_0", "ch_lbl_1", "ch_lbl_2", "ch_lbl_3"] {
        let id = sales.find(name).expect("channel mix label");
        assert!(
            sales.get::<Label>(id).is_some() || sales.get::<LayoutStyled<Label>>(id).is_some(),
            "{name} should be a Label"
        );
    }
    for name in ["ch_meter_0", "ch_meter_1", "ch_meter_2", "ch_meter_3"] {
        let id = sales.find(name).expect("channel meter");
        let st = sales.style(id).expect("meter style");
        assert!((st.size.y - 8.0).abs() <= 0.5, "{name} should stay thin");
    }

    let monitor = load_with_flat_skin(MONITOR_LAYOUT);
    assert!(
        monitor
            .get::<ProgressBar>(monitor.find("cpu_prog").expect("cpu_prog"))
            .is_some()
    );
}

#[test]
fn authored_height_to_em_converts_skin_font_size_without_overshoot() {
    let ui = load_with_flat_skin(SALES_LAYOUT);
    let em = horizon::ui::theme::authored_height_to_em(96.0 * 0.13, &ui.font);
    let height = ui.font.ascent(1.0) + ui.font.descent(1.0);
    assert!(height.is_finite() && height > 0.0);
    assert!((em * height - 96.0 * 0.13).abs() < 1e-3);
    let themed = ui.theme.text_size(14.0, horizon::ui::theme::TextRole::Body);
    assert!(themed.is_finite() && themed > 0.0);
}
