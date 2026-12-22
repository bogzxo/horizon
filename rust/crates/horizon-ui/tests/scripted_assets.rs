//! Keep the original layout inputs in the contract, including callback bodies.
use horizon_ui::choices::Dropdown;
use horizon_ui::controls::{Label, ProgressBar, Slider, Toggle};
use horizon_ui::layout_script::{LayoutOptions, ScriptedLayout, UiLayout, read};
use horizon_ui::{Action, Ui};

macro_rules! asset {
    ($path:literal) => {
        include_str!(concat!("../../../../", $path))
    };
}

#[test]
fn shipped_layouts_build_named_controls() {
    for source in [
        asset!("samples/HelloDesktopApp/Assets/layout.hor"),
        asset!("samples/AcrylicBank/Assets/ui/bank.hor"),
        asset!("samples/SalesDashboard/Assets/ui/dashboard.hor"),
        asset!("samples/SystemMonitor/Assets/ui/monitor.hor"),
        asset!("Horizon.Testing/Assets/examples/ui/dungeon_hud.hor"),
        asset!("Horizon.Testing/Assets/examples/ui/town_hud.hor"),
        asset!("Horizon.Testing/Assets/examples/ui/settings.hor"),
        asset!("Horizon/Assets/uix/diagnostics/performance_pill.hor"),
        asset!("Horizon/Assets/uix/diagnostics/performance_pass.hor"),
        asset!("Horizon/Assets/uix/diagnostics/performance_card.hor"),
    ] {
        let mut ui = Ui::new();
        let layout = UiLayout::load(&mut ui, source, "fixture").unwrap();
        assert!(!layout.parts.is_empty());
    }
}

#[test]
fn gallery_preserves_row_limit_wrap_and_hover_help() {
    let mut ui = Ui::new();
    let gallery = UiLayout::load(
        &mut ui,
        asset!("Horizon.Testing/Assets/examples/ui/gallery.hor"),
        "gallery",
    )
    .unwrap();
    let fruit = read::<Dropdown<String>>(&ui, gallery.get("fruit").unwrap()).unwrap();
    assert_eq!(fruit.max_rows(), 5);
    assert_eq!(fruit.selected(), Some(4));
    assert!(
        read::<Label>(&ui, gallery.get("about").unwrap())
            .unwrap()
            .wrap
    );
    assert!(ui.tooltip(gallery.get("hover").unwrap()).is_some());
}

#[test]
fn panel_closures_update_other_controls() {
    let mut ui = Ui::new();
    let mut panel = ScriptedLayout::load(
        &mut ui,
        asset!("Horizon.Testing/Assets/examples/ui/scripted_panel.hor"),
        "panel",
        LayoutOptions::default(),
    )
    .unwrap();
    let more = panel.get("more").unwrap();
    let numbers = panel.get("numbers").unwrap();
    ui.get_mut::<Toggle>(numbers).unwrap().on = false;
    assert!(
        panel
            .dispatch(
                &mut ui,
                [(more, Action::Pressed), (numbers, Action::Changed)]
            )
            .is_empty()
    );
    assert!(!panel.failed(), "{:?}", panel.error());
    let bar = read::<ProgressBar>(&ui, panel.get("charge").unwrap()).unwrap();
    assert!(!bar.show_text);
    assert!((bar.value - 0.6).abs() < 0.001);
    assert_eq!(
        read::<Slider>(&ui, panel.get("level").unwrap())
            .unwrap()
            .value,
        bar.value
    );
}

#[test]
fn a_failed_load_preserves_borrowed_widgets_and_layer_visibility() {
    let mut ui = Ui::new();
    let old = ui.add(Label::new("original"));
    ui.set_name(old, "existing");
    let result = UiLayout::load(
        &mut ui,
        r#"
        let borrowed = compositor.find("existing");
        borrowed.text = "temporary";
        compositor.hidden_layers(["tools"]);
        let heading = compositor.label({ intro: "invalid" });
    "#,
        "bad",
    );
    assert!(result.is_err());
    assert_eq!(ui.roots(), &[old]);
    assert_eq!(read::<Label>(&ui, old).unwrap().text(), "original");
    assert!(ui.is_layer_visible("tools"));
}

#[test]
fn scalar_globals_do_not_alias_controls() {
    let mut ui = Ui::new();
    let panel = UiLayout::load(
        &mut ui,
        r#"
let bar = compositor.progress_bar({ progress: 0.2 });
let zero = 0;
let count = compositor.number_box({ value: 2.5, is_integer: true });
bar.segments = count.value;
bar.ghost = bar.progress + 0.3;
bar.reverse = true;
"#,
        "properties",
    )
    .unwrap();
    assert!(panel.get("zero").is_none());
    let bar = read::<ProgressBar>(&ui, panel.get("bar").unwrap()).unwrap();
    assert_eq!(bar.segments, 2);
    assert!(bar.reverse);
    assert!((bar.ghost - 0.5).abs() < 1e-5);
}

#[test]
fn stale_callback_target_cannot_reach_a_reused_slot() {
    let mut ui = Ui::new();
    let mut panel = ScriptedLayout::load(
        &mut ui,
        r#"
let heading = compositor.label({ text: "original" });
let target = compositor.label({ text: "gone" });
let click = compositor.button({ label: "Go", on_pressed: func() {
    heading.text = "temporary";
    compositor.hidden_layers(["tools"]);
    target.text = "wrong";
} });
"#,
        "stale",
        LayoutOptions::default(),
    )
    .unwrap();
    let click = panel.get("click").unwrap();
    assert!(ui.remove(panel.get("target").unwrap()));
    let replacement = ui.add(Label::new("new"));
    let _ = panel.dispatch(&mut ui, [(click, Action::Pressed)]);
    assert!(panel.failed());
    assert!(ui.is_layer_visible("tools"));
    assert_eq!(
        read::<Label>(&ui, panel.get("heading").unwrap())
            .unwrap()
            .text(),
        "original"
    );
    assert_eq!(read::<Label>(&ui, replacement).unwrap().text(), "new");
}

#[test]
fn text_focus_leaves_navigation_selection_in_place() {
    use horizon_ui::controls::{Button, TextBox};
    let mut ui = Ui::new();
    let selected = ui.add(Button::new("Accept"));
    let field = ui.add(TextBox::new(""));
    ui.set_focus(Some(selected));
    ui.set_keyboard_focus(Some(field));
    assert_eq!(ui.focused(), Some(field));
    assert_eq!(ui.navigation_selection(), Some(selected));
}
