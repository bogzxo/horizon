//! What a right click on the settings page offers, and the words the funnel at the end of the search puts in it. The
//! menus are the ones of `SettingsPage` in Horizon.UI (`MenuOf`, `SectionMenu`, `PartMenu` and `FilterMenu`), built as
//! the same `MenuModel` the menu bar and the context menu control take, so what a test reads is what the control draws.
use super::model::*;
use super::page::*;
use crate::Widget;
use crate::commands::{MenuItemModel, MenuModel};
use crate::menus::ContextMenu;
use glam::Vec2;
use horizon_hidl::Value;

/// What an item of a settings menu does when it is picked.
#[derive(Clone, Debug, PartialEq)]
enum MenuAction {
    /// Every setting of these put back to its default.
    Reset(Vec<String>),
    /// A text handed to the clipboard.
    Copy(String),
    /// A word put on the end of the search.
    AddToSearch(&'static str),
    /// Every change on the page reset, asked for first.
    ResetAll,
}

/// A menu the page offers and what each of its items does. The items of `model` are numbered from one, in the order
/// they are in, and `SettingsPage::pick_menu` does the one with a number.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsMenu {
    pub model: MenuModel,
    actions: Vec<MenuAction>,
}

impl SettingsMenu {
    fn new(title: impl Into<String>) -> Self {
        Self {
            model: MenuModel::new(title),
            actions: Vec::new(),
        }
    }

    fn add(&mut self, label: impl Into<String>, action: MenuAction) -> &mut MenuItemModel {
        self.actions.push(action);
        let id = self.actions.len() as u64;
        self.model.add_item(MenuItemModel::action(id, label));
        self.model
            .items
            .last_mut()
            .expect("an item was just pushed")
    }

    /// The labels of the items there are, a rule between them left out.
    pub fn labels(&self) -> Vec<&str> {
        self.model
            .items
            .iter()
            .filter(|item| !item.is_separator)
            .map(|item| item.label.as_str())
            .collect()
    }

    /// Whether there is nothing to offer.
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    /// The number of the item with this label, `None` for one the menu hasn't got.
    pub fn id_of(&self, label: &str) -> Option<u64> {
        self.model
            .items
            .iter()
            .find(|item| !item.is_separator && item.label == label)
            .and_then(|item| item.id)
    }
}

/// A menu being shown, the control that draws it and the menu it was made from.
pub(super) struct Popup {
    pub menu: SettingsMenu,
    pub widget: ContextMenu,
}

impl SettingsPage {
    /// What a right click on a row offers: its reset while it's changed, its key copied and the line the file has for
    /// it copied. A page that is for values (`copy_values`) offers the value instead. `None` for a key with no row.
    pub fn row_menu(&self, key: &str) -> Option<SettingsMenu> {
        let setting = self.setting(key)?;
        let mut menu = SettingsMenu::new(setting.title.clone());
        if self.disabled_reason(key).is_none() && self.modified.contains(key) {
            menu.add(
                self.texts.reset_setting.clone(),
                MenuAction::Reset(vec![key.to_owned()]),
            );
            menu.model.add_separator();
        }
        // A secret's value is never copied out, the box it's typed in won't either
        let secret = setting.kind == SettingKind::Secret;
        if self.copy_values {
            if !secret {
                menu.add(
                    self.texts.copy_value.clone(),
                    MenuAction::Copy(self.value_text(key)),
                );
            }
            return Some(menu);
        }
        menu.add(self.texts.copy_id.clone(), MenuAction::Copy(key.to_owned()));
        if !secret && let Some(line) = self.line_of(key) {
            menu.add(self.texts.copy_line.clone(), MenuAction::Copy(line));
        }
        Some(menu)
    }

    /// What a right click on a section down the left offers, every change in it reset in one go while it has some.
    /// Empty for a section with nothing changed.
    pub fn section_menu(&self, group: &str) -> SettingsMenu {
        let named = self.group_title(group);
        let under = named
            .split_once(" · ")
            .map_or(named.as_str(), |(_, under)| under)
            .to_owned();
        let mut menu = SettingsMenu::new(under.clone());
        let changed: Vec<String> = self
            .settings
            .iter()
            .filter(|setting| setting.group == group && self.modified.contains(&setting.key))
            .map(|setting| setting.key.clone())
            .collect();
        if !changed.is_empty() {
            let label = SettingsTexts::counted(
                &self.texts.reset_section_one,
                &self.texts.reset_section_many,
                changed.len(),
                &[("section", &under)],
            );
            menu.add(label, MenuAction::Reset(changed));
        }
        menu
    }

    /// What a right click on a part's heading down the left offers, every change in the part reset in one go while it
    /// has some, and every change on the page while the page asks first. Empty for a part with nothing changed.
    pub fn part_menu(&self, part: &str) -> SettingsMenu {
        let mut menu = SettingsMenu::new(part.to_owned());
        let changed = self.modified_keys(Some(part));
        if !changed.is_empty() {
            let label = SettingsTexts::counted(
                &self.texts.reset_part_one,
                &self.texts.reset_part_many,
                changed.len(),
                &[("part", part)],
            );
            menu.add(label, MenuAction::Reset(changed));
        }
        self.add_reset_all(&mut menu);
        menu
    }

    /// What the funnel at the end of the search offers: the words that narrow it (`@modified`, `@id:`, `@section:`,
    /// `@common` when the page has commonly used settings) and under them every change reset while the page asks first.
    pub fn filter_menu(&self) -> SettingsMenu {
        let mut menu = SettingsMenu::new(self.texts.filter.clone());
        menu.add(
            self.texts.filter_modified.clone(),
            MenuAction::AddToSearch(search::MODIFIED),
        );
        menu.add(
            self.texts.filter_id.clone(),
            MenuAction::AddToSearch(search::ID),
        );
        menu.add(
            self.texts.filter_section.clone(),
            MenuAction::AddToSearch(search::SECTION),
        );
        if !self.common.is_empty() {
            menu.add(
                self.texts.filter_common.clone(),
                MenuAction::AddToSearch(search::COMMON),
            );
        }
        self.add_reset_all(&mut menu);
        menu
    }

    // Reset all settings on the end of a menu, after a rule, only while the page asks first and something's changed
    fn add_reset_all(&self, menu: &mut SettingsMenu) {
        if !self.ask_before_reset_all {
            return;
        }
        if !menu.is_empty() {
            menu.model.add_separator();
        }
        let enabled = self.modified_count() > 0;
        menu.add(self.texts.reset_all.clone(), MenuAction::ResetAll)
            .enabled = enabled;
    }

    /// Does what the item numbered `id` of a menu the page made does. False for a number the menu hasn't got or an
    /// item that can't be picked now.
    pub fn pick_menu(&mut self, menu: &SettingsMenu, id: u64) -> bool {
        let Some(at) = (id as usize).checked_sub(1) else {
            return false;
        };
        let (Some(action), Some(item)) = (
            menu.actions.get(at),
            menu.model.items.iter().find(|i| i.id == Some(id)),
        ) else {
            return false;
        };
        if !item.can_pick() {
            return false;
        }
        match action.clone() {
            MenuAction::Reset(keys) => {
                for key in keys {
                    self.reset(&key);
                }
            }
            MenuAction::Copy(text) => self.copied = Some(text),
            MenuAction::AddToSearch(word) => self.add_to_search(word),
            MenuAction::ResetAll => self.ask_reset_all(),
        }
        true
    }

    /// How many settings on the page aren't what they come as, what Reset all settings would put back.
    pub fn modified_count(&self) -> usize {
        self.settings
            .iter()
            .filter(|setting| self.modified.contains(&setting.key))
            .count()
    }

    /// A setting the way its section of the file writes it (`wrap_code: true`), `None` while it has no value.
    pub fn line_of(&self, key: &str) -> Option<String> {
        let value = self.values.get(key)?;
        if matches!(value, Value::Null) {
            return None;
        }
        Some(format!("{key}: {}", horizon_hidl::write_value(value)))
    }

    /// A row's value as somebody would paste it: a text as it is, a choice by its label, a switch on or off.
    pub fn value_text(&self, key: &str) -> String {
        let setting = self.setting(key);
        match self.values.get(key) {
            Some(Value::String(text))
                if setting.is_some_and(|s| {
                    matches!(s.kind, SettingKind::Choice | SettingKind::Cards)
                }) =>
            {
                setting.map_or_else(|| text.clone(), |s| s.label_of(text))
            }
            Some(Value::String(text)) => text.clone(),
            Some(Value::Bool(on)) => {
                if *on {
                    self.texts.on.clone()
                } else {
                    self.texts.off.clone()
                }
            }
            Some(Value::Number(number)) => number.to_string(),
            None | Some(Value::Null) => String::new(),
            Some(other) => horizon_hidl::write_value(other),
        }
    }

    /// A word put on the end of the search, the way the funnel's menu does, the keyboard in the box after it to go on
    /// typing (the key after an `@id:`). One that is there already isn't put twice.
    pub fn add_to_search(&mut self, word: &str) {
        let mut typed = self.search.text().trim_end().to_owned();
        let there = typed
            .split_whitespace()
            .any(|already| already.eq_ignore_ascii_case(word));
        if !there {
            if !typed.is_empty() {
                typed.push(' ');
            }
            typed.push_str(word);
        }
        // `@id:` wants its key typed straight after it, the rest a space to type the next word
        if !word.ends_with(':') {
            typed.push(' ');
        }
        self.set_search(&typed);
        self.focus_search();
    }

    /// Shows a menu where the pointer is, the control that draws it taking the keyboard and the pointer until it's
    /// picked from or let go of.
    pub(super) fn open_menu(&mut self, menu: SettingsMenu, at: Vec2) {
        if !menu.model.has_shown_actions() {
            return;
        }
        self.commit_editor();
        self.dropdown = None;
        let mut widget = ContextMenu::new(menu.model.clone());
        if let Some(theme) = self.theme {
            widget.theme_changed(&theme);
        }
        widget.open_at(at);
        self.popup = Some(Popup { menu, widget });
    }

    /// Whether a menu is open on the page.
    pub fn menu_open(&self) -> bool {
        self.popup.as_ref().is_some_and(|p| p.widget.is_open())
    }

    /// The menu open on the page, `None` while there is none.
    pub fn open_menu_model(&self) -> Option<&SettingsMenu> {
        self.popup.as_ref().map(|p| &p.menu)
    }

    /// The key of the row flashing from being gone to, `None` once it has faded.
    pub fn flashing_key(&self) -> Option<&str> {
        let (index, left) = self.flash?;
        (left > 0.0).then(|| self.settings[index].key.as_str())
    }

    /// What the line under a row says of its current result, `None` for no status.
    pub fn status_shown(&self, key: &str) -> Option<String> {
        self.status_text(key)
    }

    /// The label of the button after a row's status, `None` for none (it only shows while there is a status).
    pub fn status_action_shown(&self, key: &str) -> Option<String> {
        self.status_action_label(key)
    }

    /// The button on a row's status pressed, for a test. False for a row without one.
    pub fn press_status_action(&mut self, key: &str) -> bool {
        let Some(action) = self.status_action(key) else {
            return false;
        };
        (action.invoke)();
        true
    }

    /// What a row's name says, for a test to see what a search lit in it.
    pub fn title_shown(&self, key: &str) -> Option<String> {
        self.setting(key).map(|setting| setting.title.clone())
    }

    /// What a row's sentence says: all of a short help, and of a long one the first sentence, or all of it while a word of the
    /// search is only in the rest.
    /// `None` for a row with no sentence or none on the page.
    pub fn help_shown(&self, key: &str) -> Option<String> {
        let setting = self.setting(key)?;
        (!setting.help.is_empty() && !self.compact_rows).then(|| self.help_for(setting))
    }

    /// The sentence a row shows: all of a short help, and the first one of a long help, or all of it when the search found a word
    /// only in the rest.
    pub(super) fn help_for(&self, setting: &UiSetting) -> String {
        let short = first_sentence(&setting.help);
        if short.len() == setting.help.len() || setting.help.len() <= SHORT_HELP {
            return short.to_owned();
        }
        let short_lower = short.to_lowercase();
        let rest = self.query.words.iter().any(|word| {
            !word.is_empty()
                && !short_lower.contains(&word.to_lowercase())
                && setting.help.to_lowercase().contains(&word.to_lowercase())
        });
        if rest {
            setting.help.clone()
        } else {
            short.to_owned()
        }
    }

    /// What a number's box says it can be, "Between 1 and 16", `None` for one with no ends.
    pub fn range_text(&self, key: &str) -> Option<String> {
        let setting = self.setting(key)?;
        (matches!(setting.kind, SettingKind::Number | SettingKind::Whole)
            && setting.most > setting.least)
            .then(|| {
                SettingsTexts::fill(
                    &self.texts.between,
                    &[
                        ("least", &setting.number_text(setting.least)),
                        ("most", &setting.number_text(setting.most)),
                    ],
                )
            })
    }
}

use super::search;

/// What a row says of a setting in one line, or two on a narrow page. Longer texts are cut after their first sentence.
const SHORT_HELP: usize = 170;

/// The first sentence of a help text, up to a stop, question mark or exclamation mark with a space and then a capital
/// letter or a digit after it, all of it when there's no such stop. A stop inside a name (`.editorconfig`, `1.5`) has
/// no space after it.
pub fn first_sentence(said: &str) -> &str {
    let chars: Vec<(usize, char)> = said.char_indices().collect();
    for i in 0..chars.len().saturating_sub(2) {
        let (at, c) = chars[i];
        if matches!(c, '.' | '?' | '!')
            && chars[i + 1].1 == ' '
            && (chars[i + 2].1.is_uppercase() || chars[i + 2].1.is_ascii_digit())
        {
            return &said[..at + c.len_utf8()];
        }
    }
    said
}
