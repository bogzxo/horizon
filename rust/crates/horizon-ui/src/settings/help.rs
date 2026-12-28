//! The keyboard help of the page: what the keys do where the keyboard is now, for a host to show in a status line or
//! a help overlay. The C# page has none; it is the keys of `SettingsPage.Keys.cs` and `SettingsPage.Nav.cs` written
//! down, in English, not through `SettingsTexts` (a program that translates the page has its own strings for them).
use super::model::SettingKind;
use super::page::{Chrome, Focus, SettingsPage};
use super::said::localized;

/// A key and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyHelp {
    pub keys: String,
    pub does: String,
}

fn help(id: &str, keys: &str, does: &str) -> KeyHelp {
    KeyHelp {
        keys: localized(&format!("@settings.help.{id}.keys"), keys).into_owned(),
        does: localized(&format!("@settings.help.{id}.does"), does).into_owned(),
    }
}

/// The key the platform's shortcuts use.
const PRIMARY: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

impl SettingsPage {
    /// What the keys do where the keyboard is: the line being typed into, the menu or dropdown that is open, the
    /// search, the sections down the left, a setting (by what sets it) or a panel (with the keys it says it takes).
    /// What comes after the first lines is the same wherever the keyboard is on the rows.
    pub fn keyboard_help(&self) -> Vec<KeyHelp> {
        let mut out = Vec::new();
        if self.capture_is_shortcut() {
            out.push(help("chord.set", "Key combination", "Set the shortcut"));
            out.push(help(
                "chord.cancel",
                "Escape",
                "Keep the current shortcut",
            ));
            return out;
        }
        if self.dropdown.is_some() {
            out.push(help(
                "dropdown.move",
                "Up, Down, Home, End",
                "Move through the options",
            ));
            out.push(help("dropdown.pick", "Enter", "Select the option"));
            out.push(help("dropdown.close", "Esc, Tab", "Close the list"));
            return out;
        }
        if self.editor.is_some() {
            out.push(help("editor.commit", "Enter", "Apply the value"));
            out.push(help(
                "editor.cancel",
                "Escape",
                "Discard the change",
            ));
            out.push(help(
                "editor.tab",
                "Tab, Shift+Tab",
                "Apply and go to the next or previous field or row",
            ));
            out.push(help(
                "editor.home_end",
                "Home, End",
                "Go to the start or end of the line",
            ));
            out.push(help(
                "editor.up_down",
                "Up, Down",
                "Apply and go to the previous or next row",
            ));
            return out;
        }
        match &self.focus {
            Focus::Search => {
                out.push(help(
                    "search.down",
                    "Down, Enter",
                    "Go to the first setting",
                ));
                out.push(help("search.tab", "Tab", "Go to the sections"));
                out.push(help(
                    "search.escape",
                    "Escape",
                    "Clear the search. If empty, close the page",
                ));
                out.push(help(
                    "search.menu",
                    "Menu, Shift+F10",
                    "Open the filter menu",
                ));
            }
            Focus::Nav(_) | Focus::Part(..) => {
                out.push(help("nav.move", "Up, Down", "Move through the sections"));
                out.push(help("nav.ends", "Home, End", "Go to the first or last section"));
                out.push(help(
                    "nav.activate",
                    "Enter, Space",
                    "Go to the section, or expand or collapse the group",
                ));
                out.push(help("nav.fold", "Left, Right", "Expand or collapse the group"));
                out.push(help(
                    "nav.tab",
                    "Tab, Shift+Tab",
                    "Go to the settings, or back to the search",
                ));
                out.push(help(
                    "nav.menu",
                    "Menu, Shift+F10",
                    "Open the context menu",
                ));
            }
            Focus::Row(at) => {
                if let Some(setting) = self.settings.get(*at) {
                    match setting.kind {
                        SettingKind::Flag => {
                            out.push(help("row.flag.toggle", "Space, Enter", "Turn the setting on or off"));
                            out.push(help("row.flag.set", "Left, Right", "Turn the setting off or on"));
                        }
                        SettingKind::Choice | SettingKind::Cards => {
                            if self.segments(setting).is_some() {
                                out.push(help("row.choice.next", "Enter, Space", "Next option"));
                            } else {
                                out.push(help("row.choice.open", "Enter, Space", "Open the list of options"));
                            }
                            out.push(help(
                                "row.choice.step",
                                "Left, Right",
                                "Previous or next option",
                            ));
                        }
                        SettingKind::Number | SettingKind::Whole => {
                            out.push(help(
                                "row.number.step",
                                "Left, Right",
                                "Decrease or increase the number (by 10 with Shift)",
                            ));
                            out.push(help(
                                "row.number.shift",
                                "Shift+Up, Shift+Down",
                                "Increase or decrease the number",
                            ));
                            out.push(help("row.number.type", "Enter, a digit", "Enter a number"));
                        }
                        SettingKind::Shortcut => {
                            out.push(help(
                                "row.shortcut.set",
                                "Enter, Space",
                                "Record a shortcut",
                            ));
                        }
                        SettingKind::Text | SettingKind::Secret => {
                            out.push(help("row.text.type", "Enter, a character", "Edit the text"));
                        }
                        _ => out.push(help("row.other.type", "Enter", "Start editing")),
                    }
                    if self.modified.contains(&setting.key) {
                        out.push(help("row.reset", "Delete", "Reset to default"));
                    }
                }
                out.push(help(
                    "row.move",
                    "Up, Down",
                    "Previous or next setting",
                ));
                out.push(help(
                    "row.section",
                    "Alt+Up, Alt+Down",
                    "Previous or next section",
                ));
                out.push(help(
                    "row.ends",
                    "Home, End",
                    "First or last setting",
                ));
                out.push(help(
                    "row.nav",
                    &format!("{PRIMARY}+Left"),
                    "Go to the sections",
                ));
                out.push(help("row.search_slash", "/", "Go to the search"));
                out.push(help(
                    "row.menu",
                    "Menu, Shift+F10",
                    "Open the context menu of the setting",
                ));
            }
            Focus::Panel(at) => {
                if let Some(slot) = self.panels.get(*at) {
                    out.extend(
                        self.panel_key_help(&slot.group)
                            .into_iter()
                            .map(|(keys, does)| KeyHelp { keys, does }),
                    );
                }
                out.push(help(
                    "panel.move",
                    "Up, Down, Tab",
                    "Next or previous element",
                ));
                out.push(help(
                    "panel.nav",
                    &format!("{PRIMARY}+Left"),
                    "Go to the sections",
                ));
            }
            Focus::Around(Chrome::Scope(_)) => {
                out.push(help("scope.choose", "Left, Right", "Select the scope of the settings"));
                out.push(help("scope.tab", "Tab", "Go to the search"));
            }
            Focus::Around(here) => {
                let along = if matches!(here, Chrome::Link(_)) { "Up, Down" } else { "Left, Right" };
                out.push(help("around.move", along, "Previous or next scope"));
                out.push(help("around.press", "Enter, Space", "Activate"));
            }
            Focus::None => {
                out.push(help("none.enter", "Tab, Down", "Go to the settings"));
            }
        }
        out.push(help(
            "global.search",
            &format!("{PRIMARY}+F"),
            "Go to the search",
        ));
        out
    }

    fn capture_is_shortcut(&self) -> bool {
        matches!(self.capture, Some(super::page::Capture::Shortcut(_)))
            || self.chord_first.is_some()
    }
}
