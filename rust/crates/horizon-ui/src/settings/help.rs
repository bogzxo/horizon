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
            out.push(help("chord.set", "A key chord", "Set the shortcut to it"));
            out.push(help(
                "chord.cancel",
                "Escape",
                "Leave the shortcut as it was",
            ));
            return out;
        }
        if self.dropdown.is_some() {
            out.push(help(
                "dropdown.move",
                "Up, Down, Home, End",
                "Move along the choices",
            ));
            out.push(help("dropdown.pick", "Enter", "Pick the choice"));
            out.push(help("dropdown.close", "Escape, Tab", "Shut the list"));
            return out;
        }
        if self.editor.is_some() {
            out.push(help("editor.commit", "Enter", "Keep what is typed"));
            out.push(help(
                "editor.cancel",
                "Escape",
                "Leave the setting as it was",
            ));
            out.push(help(
                "editor.tab",
                "Tab, Shift+Tab",
                "Keep it and go to the next or the previous field or row",
            ));
            out.push(help(
                "editor.home_end",
                "Home, End",
                "Go to the ends of the line",
            ));
            out.push(help(
                "editor.up_down",
                "Up, Down",
                "Keep it and go to the row before or after",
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
                    "Empty the search, or close the page when it is empty",
                ));
                out.push(help(
                    "search.menu",
                    "Menu, Shift+F10",
                    "Open the filter menu",
                ));
            }
            Focus::Nav(_) | Focus::Part(..) => {
                out.push(help("nav.move", "Up, Down", "Move along the sections"));
                out.push(help("nav.ends", "Home, End", "Go to the first or the last"));
                out.push(help(
                    "nav.activate",
                    "Enter, Space",
                    "Go to the section, or fold or open the part",
                ));
                out.push(help("nav.fold", "Left, Right", "Fold or open the part"));
                out.push(help(
                    "nav.tab",
                    "Tab, Shift+Tab",
                    "Go to the settings or back to the search",
                ));
                out.push(help(
                    "nav.menu",
                    "Menu, Shift+F10",
                    "Open the menu of the section or the part",
                ));
            }
            Focus::Row(at) => {
                if let Some(setting) = self.settings.get(*at) {
                    match setting.kind {
                        SettingKind::Flag => {
                            out.push(help("row.flag.toggle", "Space, Enter", "Turn it on or off"));
                            out.push(help("row.flag.set", "Left, Right", "Turn it off or on"));
                        }
                        SettingKind::Choice | SettingKind::Cards => {
                            if self.segments(setting).is_some() {
                                out.push(help("row.choice.next", "Enter, Space", "Go to the next choice"));
                            } else {
                                out.push(help("row.choice.open", "Enter, Space", "Open the choices"));
                            }
                            out.push(help(
                                "row.choice.step",
                                "Left, Right",
                                "Step along the choices",
                            ));
                        }
                        SettingKind::Number | SettingKind::Whole => {
                            out.push(help(
                                "row.number.step",
                                "Left, Right",
                                "Step the number (Shift for ten)",
                            ));
                            out.push(help(
                                "row.number.shift",
                                "Shift+Up, Shift+Down",
                                "Step the number",
                            ));
                            out.push(help("row.number.type", "Enter, a digit", "Type a number"));
                        }
                        SettingKind::Shortcut => {
                            out.push(help(
                                "row.shortcut.set",
                                "Enter, Space",
                                "Press the keys to set",
                            ));
                        }
                        SettingKind::Text | SettingKind::Secret => {
                            out.push(help("row.text.type", "Enter, a character", "Type into it"));
                        }
                        _ => out.push(help("row.other.type", "Enter", "Start typing into it")),
                    }
                    if self.modified.contains(&setting.key) {
                        out.push(help("row.reset", "Delete", "Put it back to its default"));
                    }
                }
                out.push(help(
                    "row.move",
                    "Up, Down",
                    "Go to the setting before or after",
                ));
                out.push(help(
                    "row.section",
                    "Alt+Up, Alt+Down",
                    "Go to the section before or after",
                ));
                out.push(help(
                    "row.ends",
                    "Home, End",
                    "Go to the first or the last setting",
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
                    "Open the menu of the setting",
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
                    "Go on to the next or the previous place",
                ));
                out.push(help(
                    "panel.nav",
                    &format!("{PRIMARY}+Left"),
                    "Go to the sections",
                ));
            }
            Focus::Around(Chrome::Scope(_)) => {
                out.push(help("scope.choose", "Left, Right", "Choose whom the settings are for"));
                out.push(help("scope.tab", "Tab", "Go to the search"));
            }
            Focus::Around(here) => {
                let along = if matches!(here, Chrome::Link(_)) { "Up, Down" } else { "Left, Right" };
                out.push(help("around.move", along, "Go to the one before or after"));
                out.push(help("around.press", "Enter, Space", "Press it"));
            }
            Focus::None => {
                out.push(help("none.enter", "Tab, Down", "Go into the page"));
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
