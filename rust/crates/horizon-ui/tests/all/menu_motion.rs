use horizon_ui::commands::{Choice, MenuItemModel, MenuModel};
use horizon_ui::menus::{CommandPalette, ContextMenu, MenuBar};

#[test]
fn menu_bar_builds_and_supports_nested_and_overflow_entries() {
    let mut bar = MenuBar::new();
    let file = bar.add_menu_title("&File");
    assert!(bar.add_item_action(file, "New", 1, "Ctrl+N"));
    assert!(bar.add_separator(file));
    let mut recent = MenuModel::new("Recent");
    recent.add_item(MenuItemModel::action(2, "A.txt"));
    assert!(bar.add_nested_menu(file, recent));
    // API remains usable after construction.
    assert!(bar.menu_mut(file).is_some());
}

#[test]
fn command_palette_async_generation_rejects_stale_results() {
    let mut p = CommandPalette::new("Commands", vec![Choice::from_legacy_written("File: Save")]);
    let g1 = p.begin_search("sa");
    let _g2 = p.begin_search("sav");
    // stale generation must be rejected
    let applied_stale = p.apply_search_results(horizon_ui::commands::ChooserSearchResults {
        generation: g1,
        query: "sa".into(),
        items: vec![Choice::from_legacy_written("Old: Result")],
    });
    assert!(!applied_stale);
}

#[test]
fn context_menu_open_close_state() {
    let mut menu = MenuModel::new("Ctx");
    menu.add_item(MenuItemModel::action(10, "Run"));
    let mut ctx = ContextMenu::new(menu);
    assert!(!ctx.is_open());
    ctx.open_at(10.0, 20.0);
    assert!(ctx.is_open());
    ctx.close();
    assert!(!ctx.is_open());
}
