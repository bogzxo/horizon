//! A menu bar, a menu of a right click and every state of a row in them, first with the keyboard alone and then with the pointer.
use horizon::input::Modifiers;
use horizon::prelude::*;
use horizon_ui::commands::MenuModel;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::controls::TextBox;
use horizon_ui::menus::{ContextMenu, MenuBar, MenuEntries};
use horizon_ui::prelude::*;
use horizon_ui::theme::Tone;

use crate::GalleryScene;
use crate::harness::Script;
use crate::ui_check::{CheckState, UiCheckScene};

struct Menus {
    compositor: UiCompositor,
    module: ModuleId,
    bar: WidgetId,
    /// Narrower, so some of its menus are behind the button at its end.
    narrow: WidgetId,
    around: WidgetId,
    text: WidgetId,
    /// The names of the rows by their numbers less one, for the bars and for the menu of the right click.
    names: Vec<&'static str>,
    picked: Vec<&'static str>,
}

impl Menus {
    fn ui(&self) -> &Ui {
        &self.compositor.module(self.module).unwrap().ui
    }

    fn ui_mut(&mut self) -> &mut Ui {
        &mut self.compositor.module_mut(self.module).unwrap().ui
    }

    fn is_open(&self, bar: WidgetId) -> bool {
        self.ui().get::<MenuBar>(bar).is_some_and(MenuBar::is_open)
    }

    fn open_around(&mut self, by_keys: bool) {
        let around = self.around;
        let ui = self.ui_mut();
        if let Some(menu) = ui.get_mut::<ContextMenu>(around) {
            menu.open_at(vec2(980.0, 420.0));
            if by_keys {
                menu.light_first();
            }
        }
        ui.set_focus(Some(around));
    }
}

impl CheckState for Menus {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }

    fn status(&self) -> String {
        self.picked.join("    ")
    }

    fn after_update(&mut self, _: f32) {
        for (_, _, action) in self.compositor.drain_actions() {
            if let Action::Command(number) = action {
                self.picked.extend(self.names.get(number as usize - 1));
            }
        }
    }
}

/// A menu with everything that a row can be: with keys, checked, off with its reason, with how things stand at its end, one that
/// can't be undone, one with a menu inside, and a head above rows that belong together.
fn git() -> MenuEntries<&'static str> {
    let mut branches = MenuEntries::new();
    for name in ["Rename Branch...", "Merge a Branch...", "Rebase onto a Branch..."] {
        branches.add(name, name);
    }
    let mut rows = MenuEntries::new();
    rows.add_head("Merge of gate, 2 conflicts left");
    rows.add("Next Conflict", "Next Conflict").shortcut = "F8".to_owned();
    rows.add("Continue Merge", "Continue Merge").off_because("conflicts are left");
    rows.add("Abort Merge", "Abort Merge").is_destructive = true;
    rows.add_separator();
    rows.add("Pull", "Pull").end = "nothing new".to_owned();
    let push = rows.add("Push", "Push");
    (push.end, push.end_tone) = ("2 commits".to_owned(), Tone::Accent);
    rows.add("Commit...", "Commit...").shortcut = "Ctrl+Enter".to_owned();
    rows.add_separator();
    rows.add("Blame", "Blame").checked = true;
    rows.add_menu("Branches", branches);
    rows
}

fn bar_of(titles: &[&str]) -> (Vec<MenuModel>, Vec<&'static str>) {
    let mut all = MenuEntries::new();
    for title in titles {
        all.add_menu(*title, git());
    }
    let (model, names) = all.into_parts();
    let named = |(title, item): (&&str, horizon_ui::commands::MenuItemModel)| MenuModel { title: (*title).to_owned(), ..item.submenu.unwrap_or_default() };
    (titles.iter().zip(model.items).map(named).collect(), names)
}

pub fn scene() -> impl GalleryScene {
    let mut compositor = UiCompositor::new();
    compositor.design_size = Some(vec2(1600., 900.));
    let module = compositor.create_named("menus");
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    let mut put = |ui: &mut Ui, id: WidgetId, at: Vec2, size: Vec2| {
        ui.set_style(id, Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), position: at, size, ..Default::default() });
    };
    let titles = ["File", "Edit", "View", "Go", "Git", "Help"];
    let (menus, names) = bar_of(&titles);
    let [bar, narrow] = [(60.0, 700.0), (980.0, 170.0)].map(|(x, width)| {
        let mut bar = MenuBar::new();
        bar.set_menus(menus.clone());
        let id = ui.add(bar);
        put(ui, id, vec2(x, 240.0), vec2(width, 30.0));
        id
    });
    let text = ui.add(TextBox::new("The keyboard comes back here"));
    put(ui, text, vec2(60.0, 180.0), vec2(320.0, 32.0));
    let around = ui.add(ContextMenu::new(git().into_parts().0));
    put(ui, around, vec2(0.0, 0.0), vec2(1.0, 1.0));
    let state = Menus { compositor, module, bar, narrow, around, text, names, picked: Vec::new() };

    let mut t = Script::<Menus>::new("Menus");
    let alt = Modifiers { alt: true, ..Modifiers::default() };
    t.wait();
    t.run(|s| {
        let text = s.text;
        s.ui_mut().set_focus(Some(text));
    });
    t.chord(alt, Key::V);
    t.check("Alt and a letter open a menu", |s| s.is_open(s.bar) != s.is_open(s.narrow));
    t.press(Key::P);
    t.check("a letter starts its row", |s| s.picked == ["Push"] || s.picked == ["Pull"]);
    t.check("the keyboard is back", |s| s.ui().focused() == Some(s.text));
    t.run(|s| {
        s.picked.clear();
        let bar = s.bar;
        s.ui_mut().set_focus(Some(bar));
        s.ui_mut().get_mut::<MenuBar>(bar).unwrap().open_menu(4);
    });
    t.press(Key::Down);
    t.press(Key::Enter);
    t.check("a row that is off does nothing and stays", |s| s.picked.is_empty() && s.is_open(s.bar));
    t.press(Key::End);
    t.press(Key::Right);
    t.press(Key::Down);
    t.press(Key::Enter);
    t.check("a menu inside goes with the arrows", |s| s.picked.len() == 1 && s.picked[0].contains("Branch"));
    t.run(|s| {
        s.picked.clear();
        let narrow = s.narrow;
        assert!(s.ui_mut().get_mut::<MenuBar>(narrow).unwrap().open_menu(5));
    });
    t.settle(0.2);
    t.check("a menu without room for its title opens too", |s| s.is_open(s.narrow));
    t.press(Key::Escape);
    t.press(Key::Escape);
    t.run(|s| {
        let narrow = s.narrow;
        s.ui_mut().get_mut::<MenuBar>(narrow).unwrap().close();
        s.open_around(true);
    });
    t.press(Key::Enter);
    t.check("a right click's menu begins at its first row", |s| s.picked == ["Next Conflict"]);
    // What stays on the screen: one with the letters, one as the pointer has it.
    t.run(|s| {
        let bar = s.bar;
        s.ui_mut().get_mut::<MenuBar>(bar).unwrap().open_menu(4);
        s.open_around(false);
    });
    t.settle(0.3);
    UiCheckScene::new(state, t)
}
