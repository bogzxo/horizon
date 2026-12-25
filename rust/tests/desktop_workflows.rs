//! Application boundaries exercised with the same layout assets and state as the examples.
#[allow(dead_code)]
#[path = "../examples/acrylic_bank/data.rs"]
mod bank;
#[allow(dead_code)]
#[path = "../examples/sales_dashboard/data.rs"]
mod sales;
#[path = "../examples/hello_desktop_app/tasks.rs"]
mod tasks;
use horizon::ui::{
    Ui, controls::NumericBox, display::Graph, layout_script::UiLayout, lists::TabStripView,
    pickers::Selector,
};
#[test]
fn notes_restore_rejects_corrupt_utf8_boundaries_and_preserves_multiline_items() {
    let items = vec![
        "\u{03bb}\nsecond line".to_owned(),
        String::new(),
        "\u{1f4cb}".into(),
    ];
    assert_eq!(
        tasks::decode_tasks(&tasks::encode_tasks(&items)).unwrap(),
        items
    );
    assert!(tasks::decode_tasks("Horizon tasks 1\n1\n\u{03bb}").is_err());
    assert!(tasks::decode_tasks("Horizon tasks 1\n10\nabc").is_err());
}
#[test]
fn bank_script_and_transfer_keep_account_totals() {
    let mut ui = Ui::new();
    let layout = UiLayout::load(
        &mut ui,
        include_str!("../../samples/AcrylicBank/Assets/ui/bank.layout.hor"),
        "Assets/ui/bank.layout.hor",
    )
    .unwrap();
    assert!(
        ui.get::<NumericBox>(layout.get("amount_box").unwrap())
            .is_some()
    );
    let mut data = bank::BankData::new();
    let before = data.total_cents();
    let source = data.accounts[0].balance_cents;
    assert!(data.submit_transfer(0, 0, 100., "").is_err());
    assert!(data.submit_transfer(0, 1, 0., "").is_err());
    assert_eq!(data.accounts[0].balance_cents, source);
    data.submit_transfer(0, 1, 12.34, "transfer").unwrap();
    assert_eq!(data.total_cents(), before);
    assert_eq!(data.accounts[0].balance_cents, source - 1234);
}
#[test]
fn dashboard_hidl_region_and_filter_use_the_same_records() {
    let mut ui = Ui::new();
    let layout = UiLayout::load(
        &mut ui,
        include_str!("../../samples/SalesDashboard/Assets/ui/dashboard.layout.hor"),
        "Assets/ui/dashboard.layout.hor",
    )
    .unwrap();
    assert!(
        ui.get::<TabStripView>(layout.get("tabs").unwrap())
            .is_some()
    );
    let mut data = sales::SalesData::new();
    let first = data.deals.first().unwrap().clone();
    let selector = ui
        .get_mut::<Selector>(layout.get("region_sel").unwrap())
        .unwrap();
    assert!(selector.set_value(&first.region));
    data.active_region = selector.value().into();
    data.search_query = first.account.to_lowercase();
    let filtered = data.filtered_deals();
    assert!(!filtered.is_empty());
    assert!(filtered.iter().all(|(_, row)| row.region == first.region
        && (row.account.to_lowercase().contains(&data.search_query)
            || row.owner.to_lowercase().contains(&data.search_query))));
}
#[test]
fn monitor_has_a_live_graph_and_theme_selector() {
    let mut ui = Ui::new();
    let layout = UiLayout::load(
        &mut ui,
        include_str!("../../samples/SystemMonitor/Assets/ui/monitor.layout.hor"),
        "Assets/ui/monitor.layout.hor",
    )
    .unwrap();
    let graph = ui
        .get_mut::<Graph>(layout.get("load_graph").unwrap())
        .unwrap();
    graph.set_bars(3);
    graph.set(0, 0.3, 0.5);
    assert_eq!(graph.value(0), Some((0.3, 0.5)));
    assert!(
        ui.get::<Selector>(layout.get("theme_sel").unwrap())
            .is_some()
    );
}
