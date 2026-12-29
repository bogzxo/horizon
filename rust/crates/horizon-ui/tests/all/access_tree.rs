//! What the controls say of themselves for somebody who doesn't see them.
use horizon_core::Rect;
use horizon_hidl::Value;
use horizon_input::InputState;
use horizon_ui::accessibility::Role;
use horizon_ui::commands::{MenuItemModel, MenuModel};
use horizon_ui::controls::{Button, TextBox};
use horizon_ui::dialogs::{Dialog, DialogChoice};
use horizon_ui::lists::{LineList, LineTool, ListLine};
use horizon_ui::look::Icon;
use horizon_ui::menus::{ContextMenu, MenuBar};
use horizon_ui::panels::Panel;
use horizon_ui::settings::{MemorySource, PageButton, SettingKind, SettingsPage, UiSetting};
use horizon_ui::{Ui, Widget, WidgetId};

fn drawn(build: impl FnOnce(&mut Ui, WidgetId)) -> Ui {
    let mut ui = Ui::new();
    let root = ui.add(Panel::new());
    build(&mut ui, root);
    ui.update(&InputState::default(), Rect::new(0.0, 0.0, 600.0, 400.0), 0.016);
    ui
}

#[test]
fn a_control_says_what_it_is_and_an_icon_is_called_what_its_help_says() {
    let ui = drawn(|ui, root| {
        let save = ui.add_child(root, Button::new("Save"));
        ui.set_enabled(save, false);
        let gear = ui.add_child(root, Button::icon_tool(Icon::GEAR));
        ui.set_tooltip(gear, Some("Settings"));
        let mut name = TextBox::new("Mika");
        name.set_placeholder("Name");
        ui.add_child(root, name);
        let mut secret = TextBox::new("1234");
        secret.set_secret(true);
        secret.set_placeholder("Password");
        ui.add_child(root, secret);
    });
    let all = ui.access_tree();
    let found = |role, name: &str| all.iter().find_map(|node| node.find(role, name)).unwrap_or_else(|| panic!("{name} in {all:?}"));
    assert!(found(Role::Button, "Save").is_disabled);
    assert!(!found(Role::Button, "Settings").is_disabled);
    assert_eq!(found(Role::TextInput, "Name").value, "Mika");
    assert_eq!(found(Role::PasswordInput, "Password").value, "", "nobody in the room hears it");
    assert!(all.iter().all(|node| node.nameless().is_empty()), "{all:?}");
}

#[test]
fn a_list_says_its_lines_and_what_is_hidden_says_nothing() {
    let ui = drawn(|ui, root| {
        let mut list = LineList::new("Close without changes");
        let head = ListLine { name: "Changes".to_owned(), is_head: true, opens: Some(true), ..ListLine::default() };
        let file = ListLine {
            name: "Gate.hor".to_owned(),
            note: "scripts".to_owned(),
            depth: 1,
            tools: vec![LineTool::new(Icon::ADD, "Stage")],
            ..ListLine::default()
        };
        list.set_lines(vec![head, file]);
        list.choose(Some(1));
        let list = ui.add_child(root, list);
        ui.set_access_name(list, Some("Changed files"));
        let gone = ui.add_child(root, Button::new("Gone"));
        ui.set_visible(gone, false);
    });
    let all = ui.access_tree();
    let tree = all.iter().find_map(|node| node.find(Role::Tree, "Changed files")).expect("the list");
    let [head, file] = &tree.children[..] else { panic!("{tree:?}") };
    assert_eq!((head.name.as_str(), head.is_expanded, head.place), ("Changes", Some(true), Some((0, 2))));
    assert_eq!((file.name.as_str(), file.description.as_str(), file.level), ("Gate.hor", "scripts", 1));
    assert!(file.is_selected && file.find(Role::Button, "Stage").is_some(), "{file:?}");
    assert!(all.iter().all(|node| node.find(Role::Button, "Gone").is_none()));
    assert!(all.iter().all(|node| node.nameless().is_empty()), "{all:?}");
}

const WINDOW: Rect = Rect::new(0.0, 0.0, 1200.0, 800.0);

fn git_menu() -> MenuModel {
    let mut inside = MenuModel::new("");
    inside.add_item(MenuItemModel::action(3, "Rename..."));
    let mut menu = MenuModel::new("&Git");
    let mut pull = MenuItemModel::action(1, "&Pull");
    pull.shortcut = "Ctrl+Shift+P".to_owned();
    pull.end = "3 behind".to_owned();
    menu.add_item(pull);
    menu.add_separator();
    let mut push = MenuItemModel::action(2, "Push");
    (push.enabled, push.why) = (false, "nothing to push".to_owned());
    menu.add_item(push);
    menu.add_item(MenuItemModel::submenu("Branches", inside));
    let mut blame = MenuItemModel::action(4, "Blame");
    blame.checked = true;
    menu.add_item(blame);
    menu
}

#[test]
fn a_menu_says_its_rows_with_their_keys_and_why_one_is_off() {
    let mut bar = MenuBar::new();
    bar.set_menus(vec![git_menu()]);
    let place = Rect::new(0.0, 0.0, 600.0, 30.0);
    let shut = bar.access_node(place).expect("the bar");
    let title = shut.find(Role::MenuItem, "Git").expect("the title without the sign of its letter");
    assert_eq!((title.is_expanded, title.children.len()), (Some(false), 0));
    bar.open_menu(0);
    let open = bar.access_node(place).expect("the bar");
    assert!(open.nameless().iter().all(|node| node.role == Role::Menu), "{open:?}");
    let pull = open.find(Role::MenuItem, "Pull").expect("a row");
    assert_eq!((pull.keys.as_str(), pull.value.as_str(), pull.place), ("Ctrl+Shift+P", "3 behind", Some((0, 4))));
    let push = open.find(Role::MenuItem, "Push").expect("a row that is off");
    assert_eq!((push.is_disabled, push.description.as_str(), push.place), (true, "nothing to push", Some((1, 4))));
    assert_eq!(open.find(Role::MenuItem, "Branches").expect("a menu inside").is_expanded, Some(false));
    assert_eq!(open.find(Role::MenuItemCheckBox, "Blame").expect("a tick").is_checked, Some(true));

    let mut menu = ContextMenu::new(git_menu());
    assert!(menu.access_node(WINDOW).is_none(), "one that isn't open says nothing");
    menu.open_at(glam::Vec2::new(40.0, 50.0));
    let open = menu.access_node(WINDOW).expect("the menu");
    assert_eq!((open.role, open.children.len()), (Role::Menu, 4));
}

#[test]
fn a_question_says_what_it_is_about_and_which_answer_enter_gives() {
    let answers = vec![DialogChoice::new("Delete").risky(true), DialogChoice::new("Keep Changes")];
    let dialog = Dialog::new("Delete the folder?", "It can't be brought back.", answers).with_code("D:/projects/yard");
    let node = dialog.access_node(WINDOW).expect("the question");
    assert_eq!((node.role, node.name.as_str()), (Role::AlertDialog, "Delete the folder?"));
    assert_eq!((node.value.as_str(), node.description.as_str()), ("D:/projects/yard", "It can't be brought back."));
    assert_eq!(node.find(Role::Button, "Keep Changes").expect("an answer").keys, "Enter", "the careful one");
    assert_eq!(node.find(Role::Button, "Delete").expect("an answer").keys, "");
    let unnamed = Dialog::new("", "It works.", Vec::new()).access_node(WINDOW).expect("the message");
    assert_eq!((unnamed.name.as_str(), unnamed.nameless().len()), ("It works.", 0));
}

#[test]
fn a_page_of_settings_says_names_values_with_units_and_what_has_changed() {
    let scale = UiSetting::new("scale", "UI Scale", SettingKind::Number, "How large everything is.").group("Look").range(0.5, 3.0);
    let theme = UiSetting::new("theme", "Theme", SettingKind::Choice, "").group("Look").choices(["dark", "light"]);
    let settings = vec![
        scale.shown(100.0, "%"),
        UiSetting::new("wrap", "Word Wrap", SettingKind::Flag, "Long lines go on below.").group("Look"),
        theme.choice_labels(["Midnight", "Paper"]),
        UiSetting::new("key", "Key", SettingKind::Secret, "").group("Look"),
    ];
    let defaults = vec![
        ("scale".to_owned(), Value::Number(1.0)),
        ("wrap".to_owned(), Value::Bool(true)),
        ("theme".to_owned(), Value::String("dark".to_owned())),
        ("key".to_owned(), Value::String("hush".to_owned())),
    ];
    let mut page = SettingsPage::new().with_source(MemorySource::new("test", settings, defaults));
    page.show_close = true;
    page.set_foot("Saved in settings.json", vec![PageButton::new("Open File")]);
    assert!(page.enter("scale", Value::Number(1.25)));
    let node = page.access_node(WINDOW).expect("the page");
    assert!(node.nameless().is_empty(), "{node:?}");
    assert_eq!(node.find(Role::SpinButton, "UI Scale").expect("a number").value, "125 %");
    let wrap = node.find(Role::Switch, "Word Wrap").expect("a switch");
    assert_eq!((wrap.is_checked, wrap.description.as_str()), (Some(true), "Long lines go on below."));
    assert_eq!(node.find(Role::ComboBox, "Theme").expect("a choice").value, "Midnight");
    assert_eq!(node.find(Role::PasswordInput, "Key").expect("a secret").value, "", "nobody in the room hears it");
    assert_eq!(node.find(Role::TreeItem, "Look").expect("the section").value, "1 changed");
    assert_eq!(node.find(Role::Status, "Saved in settings.json").map(|foot| foot.role), Some(Role::Status));
    assert!(node.find(Role::Button, "Open File").is_some() && node.find(Role::Heading, "Look").is_some());
}

#[test]
fn a_row_at_the_edge_of_a_list_has_its_visible_bounds() {
    let mut list = LineList::new("None");
    list.set_lines((0..8).map(|i| ListLine { name: format!("row-{i}"), ..ListLine::default() }).collect());
    // Tall enough for two full rows and the top sliver of the third.
    let bounds = Rect::new(10.0, 20.0, 200.0, 62.0);
    let node = list.access_node(bounds).expect("the list");
    let third = node.find(Role::ListBoxOption, "row-2").expect("the edge row");
    assert!(bounds.contains(third.bounds.center()), "visible center lies in the list: {:?}", third.bounds);
    assert!(third.bounds.bottom() <= bounds.bottom() + 0.01);
    assert_eq!(list.at(bounds, third.bounds.center()), Some(2));
}
