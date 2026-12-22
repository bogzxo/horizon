//! The four switches of the terminal pane (`terminal_widget::FeatureSettings`) as typed settings: what a settings page
//! lists, the values it starts with, and the way back from what the page says to the struct `apply_features` takes.
//!
//! C# reference: only the minimap has a settings key in Horizon, `terminal_minimap` (`Horizon.Terminal/Hosting/
//! TerminalSettings.cs`, a flag that is on unless the file says otherwise, shown in `TerminalSettingsForm` under
//! Display). Ligatures, the ligature cut back at the cursor and smart blocks are not settings in C#: the terminal's
//! `TerminalLigatures.Shape` takes `enabled` as a parameter and the editor's `SplitLigaturesAtCaret` is a property of
//! the editor, so what their keys are called, whether they are in a settings file at all and which section holds them
//! is the application's decision. The names this file uses for them (`terminal_ligatures`, `terminal_split_ligatures`,
//! `terminal_smart_blocks`) are the Rust port's own suggestion, kept in [`FeatureKeys`] so an application renames them
//! in one place, and nothing here registers a key anywhere: the binding is a value the application makes and holds,
//! not a global.
//!
//! The pane's own default for the minimap is off (`FeatureSettings::default`), C#'s settings default is on. A binding
//! starts from C#'s and says which it uses, [`TerminalFeatureSettings::with_defaults`] picks another.
use super::model::{SettingKind, UiSetting};
use super::page::{SettingsEvent, SettingsPage};
use super::source::MemorySource;
use crate::terminal_widget::FeatureSettings;
use horizon_hidl::Value;

/// The keys of the four switches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeatureKeys {
    /// `terminal_minimap`, the C# key.
    pub minimap: String,
    pub ligatures: String,
    pub split_ligatures: String,
    pub smart_blocks: String,
}

impl Default for FeatureKeys {
    fn default() -> Self {
        Self {
            minimap: "terminal_minimap".to_owned(),
            ligatures: "terminal_ligatures".to_owned(),
            split_ligatures: "terminal_split_ligatures".to_owned(),
            smart_blocks: "terminal_smart_blocks".to_owned(),
        }
    }
}

/// How an application lists the four switches, reads them back and applies them. Make one, keep it next to the page
/// and the pane, and give each its half:
///
/// ```ignore
/// let features = TerminalFeatureSettings::new();
/// page.add_source(Box::new(features.source("terminal")));      // or the same settings() and defaults() in your own source
/// pane.apply_features(&features.read_page(&page));              // what the page holds now
/// // after the page's events:
/// if features.apply_events(&page.take_events(), &mut current) { pane.apply_features(&current); }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalFeatureSettings {
    keys: FeatureKeys,
    group: String,
    defaults: FeatureSettings,
}

impl Default for TerminalFeatureSettings {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalFeatureSettings {
    /// The binding with the C# key for the minimap, on by default as in C#, and the others on as the pane has them.
    pub fn new() -> Self {
        Self {
            keys: FeatureKeys::default(),
            group: "Terminal · Features".to_owned(),
            defaults: FeatureSettings {
                minimap: true,
                ..FeatureSettings::default()
            },
        }
    }

    /// The section of the page the switches are listed in, `Part · Section`.
    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }

    /// The keys, for an application that calls them something else.
    pub fn with_keys(mut self, keys: FeatureKeys) -> Self {
        self.keys = keys;
        self
    }

    /// The values the switches have until the settings say otherwise (and a reset goes back to). Its
    /// `shell_quoting` is not a setting here and is left as the application had it.
    pub fn with_defaults(mut self, defaults: FeatureSettings) -> Self {
        self.defaults = defaults;
        self
    }

    pub fn keys(&self) -> &FeatureKeys {
        &self.keys
    }

    /// The values the switches have by default.
    pub fn defaults_value(&self) -> FeatureSettings {
        self.defaults
    }

    /// The four settings a page lists.
    pub fn settings(&self) -> Vec<UiSetting> {
        let flag = |key: &str, title: &str, help: &str| {
            UiSetting::new(key, title, SettingKind::Flag, help).group(self.group.clone())
        };
        vec![
            flag(
                &self.keys.minimap,
                "Minimap",
                "Whether every terminal has its rows drawn small down its right, the code editor's minimap for what went off the top. The rows in sight are under a slider that's dragged to scroll, a click anywhere else goes there, and the prompts are marked by how their commands ended.",
            ),
            flag(
                &self.keys.ligatures,
                "Ligatures",
                "Whether the font's programming ligatures are drawn as one shape, like -> and ==.",
            ),
            flag(
                &self.keys.split_ligatures,
                "Cut the ligature under the cursor",
                "Whether the ligature the cursor is in is drawn as its separate characters, so it can be edited.",
            ),
            flag(
                &self.keys.smart_blocks,
                "Smart blocks",
                "Whether a command's output can be folded to its prompt line, how long it took is shown, and a header stays on top while a long output is read.",
            ),
        ]
    }

    /// The values each switch has by default, for a source's defaults.
    pub fn defaults(&self) -> Vec<(String, Value)> {
        vec![
            (
                self.keys.minimap.clone(),
                Value::Bool(self.defaults.minimap),
            ),
            (
                self.keys.ligatures.clone(),
                Value::Bool(self.defaults.ligatures),
            ),
            (
                self.keys.split_ligatures.clone(),
                Value::Bool(self.defaults.split_ligatures_at_cursor),
            ),
            (
                self.keys.smart_blocks.clone(),
                Value::Bool(self.defaults.smart_blocks),
            ),
        ]
    }

    /// A source held in memory with the four, for an application that keeps them its own way (or only for the
    /// session). One that keeps them in a file gives `settings()` and `defaults()` to its own `FileSectionSource`.
    pub fn source(&self, section: impl Into<String>) -> MemorySource {
        MemorySource::new(section, self.settings(), self.defaults())
    }

    /// Whether a key is one of the four.
    pub fn owns(&self, key: &str) -> bool {
        [
            &self.keys.minimap,
            &self.keys.ligatures,
            &self.keys.split_ligatures,
            &self.keys.smart_blocks,
        ]
        .iter()
        .any(|own| own.as_str() == key)
    }

    /// The switches as `get` has them (a key it has no flag for is the default), on top of `base` for the rest of the
    /// struct, so a quoting the application chose stays.
    pub fn read_over(
        &self,
        base: FeatureSettings,
        get: impl Fn(&str) -> Option<Value>,
    ) -> FeatureSettings {
        let flag = |key: &str, default: bool| match get(key) {
            Some(Value::Bool(on)) => on,
            _ => default,
        };
        FeatureSettings {
            minimap: flag(&self.keys.minimap, self.defaults.minimap),
            ligatures: flag(&self.keys.ligatures, self.defaults.ligatures),
            split_ligatures_at_cursor: flag(
                &self.keys.split_ligatures,
                self.defaults.split_ligatures_at_cursor,
            ),
            smart_blocks: flag(&self.keys.smart_blocks, self.defaults.smart_blocks),
            ..base
        }
    }

    /// The switches as `get` has them, the rest of the struct as the pane has it by default.
    pub fn read(&self, get: impl Fn(&str) -> Option<Value>) -> FeatureSettings {
        self.read_over(FeatureSettings::default(), get)
    }

    /// The switches as a page holds them now.
    pub fn read_page(&self, page: &SettingsPage) -> FeatureSettings {
        self.read(|key| page.value_of(key).cloned())
    }

    /// What one of the page's events does to `features`: a change sets its switch, a reset puts the default back.
    /// True when `features` is different afterwards, which is when the pane is told again.
    pub fn apply_event(&self, event: &SettingsEvent, features: &mut FeatureSettings) -> bool {
        let before = *features;
        match event {
            SettingsEvent::Changed {
                key,
                value: Value::Bool(on),
            } => self.set(features, key, *on),
            SettingsEvent::Reset { key } => {
                let default = self.read(|_| None);
                let on = if *key == self.keys.minimap {
                    default.minimap
                } else if *key == self.keys.ligatures {
                    default.ligatures
                } else if *key == self.keys.split_ligatures {
                    default.split_ligatures_at_cursor
                } else {
                    default.smart_blocks
                };
                if self.owns(key) {
                    self.set(features, key, on);
                }
            }
            _ => {}
        }
        *features != before
    }

    /// The events of a page, in order, applied the same way. True when any of them changed `features`.
    pub fn apply_events(&self, events: &[SettingsEvent], features: &mut FeatureSettings) -> bool {
        events.iter().fold(false, |changed, event| {
            self.apply_event(event, features) || changed
        })
    }

    fn set(&self, features: &mut FeatureSettings, key: &str, on: bool) {
        if key == self.keys.minimap {
            features.minimap = on;
        } else if key == self.keys.ligatures {
            features.ligatures = on;
        } else if key == self.keys.split_ligatures {
            features.split_ligatures_at_cursor = on;
        } else if key == self.keys.smart_blocks {
            features.smart_blocks = on;
        }
    }
}
