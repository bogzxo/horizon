//! What the controls say of themselves for somebody who doesn't see them.
use horizon_core::Rect;
use horizon_input::InputState;
use horizon_ui::accessibility::Role;
use horizon_ui::controls::{Button, TextBox};
use horizon_ui::lists::{LineList, LineTool, ListLine};
use horizon_ui::look::Icon;
use horizon_ui::panels::Panel;
use horizon_ui::{Ui, WidgetId};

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
        let mut list = LineList::new("Nothing is changed");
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
