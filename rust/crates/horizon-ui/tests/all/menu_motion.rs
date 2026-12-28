use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton};
use horizon_ui::EventCtx;
use horizon_ui::commands::{Choice, MenuItemModel, MenuModel};
use horizon_ui::menus::{CommandPalette, ContextMenu, InnerMenu, MenuAnswer, MenuBar, MenuEntries};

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
    let mut p = CommandPalette::new(vec![Choice::from_legacy_written("File: Save")]);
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
    ctx.open_at(Vec2::new(10.0, 20.0));
    assert!(ctx.is_open());
    ctx.close();
    assert!(!ctx.is_open());
}

const WINDOW: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

fn fruits() -> MenuEntries<&'static str> {
    let mut stone = MenuEntries::new();
    stone.add("Cherry", "cherry");
    stone.add("Plum", "plum");
    let mut entries = MenuEntries::new();
    entries.add("Apple", "apple");
    entries.add_separator();
    entries.add_menu("Stone Fruit", stone);
    entries.add("Pear", "pear");
    entries
}

fn give(
    menu: &mut InnerMenu<&'static str>,
    event: InputEvent,
    at: Vec2,
) -> MenuAnswer<&'static str> {
    let mut ctx = EventCtx::new(WINDOW, WINDOW, true, true, false, true, Font::ui());
    let event = Event {
        time: 0.0,
        event,
        modifiers: Modifiers::default(),
        mouse: at,
    };
    menu.event(&mut ctx, &event)
}

#[test]
fn an_inner_menu_gives_back_what_its_entry_stands_for() {
    let at = Vec2::new(100.0, 100.0);
    let press = |menu: &mut InnerMenu<_>, at: Vec2| {
        give(menu, InputEvent::moved(at), at);
        give(menu, InputEvent::mouse(MouseButton::Left, true, at), at)
    };
    let key = |menu: &mut InnerMenu<_>, key: Key| give(menu, InputEvent::key(key, true), at);
    let open = || InnerMenu::open_at(fruits(), at).expect("a menu with entries");

    let mut menu = open();
    let bounds = menu.bounds(WINDOW).expect("a place");
    assert_eq!(bounds.min(), at);
    let last = Vec2::new(bounds.center().x, bounds.bottom() - 12.0);
    assert_eq!(press(&mut menu, last), MenuAnswer::Picked("pear"));

    let mut menu = open();
    let beside = Vec2::new(20.0, 20.0);
    assert_eq!(press(&mut menu, beside), MenuAnswer::Closed);

    // With the keys down to the menu in it and to its second entry. The pointer opened it, so nothing is lit before.
    let mut menu = open();
    assert_eq!(key(&mut menu, Key::Down), MenuAnswer::Open);
    assert_eq!(key(&mut menu, Key::Down), MenuAnswer::Open);
    assert_eq!(key(&mut menu, Key::Right), MenuAnswer::Open);
    assert_eq!(key(&mut menu, Key::Down), MenuAnswer::Open);
    assert_eq!(key(&mut menu, Key::Enter), MenuAnswer::Picked("plum"));

    assert_eq!(key(&mut open(), Key::Escape), MenuAnswer::Closed);
    assert_eq!(
        give(&mut open(), InputEvent::Focus(false), at),
        MenuAnswer::Passed
    );
    let elsewhere = InputEvent::mouse(MouseButton::Right, true, beside);
    assert_eq!(give(&mut open(), elsewhere, beside), MenuAnswer::Passed);
    assert!(InnerMenu::<u8>::open_at(MenuEntries::new(), at).is_none());
    assert_eq!(fruits().labels(), ["Apple", "Stone Fruit", "Pear"]);
}

#[test]
fn a_menu_at_the_lower_edge_ends_where_the_pointer_is() {
    let at = Vec2::new(100.0, 590.0);
    let menu = InnerMenu::open_at(fruits(), at).expect("a menu with entries");
    let bounds = menu.bounds(WINDOW).expect("a place");
    assert!(
        bounds.bottom() <= at.y + 1.0 && bounds.y >= 0.0,
        "{bounds:?}"
    );
}
