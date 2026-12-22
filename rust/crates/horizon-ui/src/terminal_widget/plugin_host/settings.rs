//! The terminal's settings as the plugin host and the programs with a screen of their own see them, over a
//! [`SettingsSource`] the application already has (a section of its settings file, or any other source).
//!
//! The bridge keeps nothing of its own. A read is the source's value, a change is checked against the setting it is for
//! (the kind, the choices, the range: [`UiSetting::coerce`]) before the source is told, and it is only said to have
//! worked when the source answers with the value afterwards. A source writes what it is told as it is told it
//! ([`SettingsSource::set`]), so there is no separate save to make.

use std::cell::RefCell;
use std::rc::Rc;

use horizon_hidl::Value;
use horizon_terminal::hidl::HostSettings;
use horizon_terminal::tui::{TuiField, TuiSettingsForm};

use crate::settings::{SettingKind, SettingsSource, UiSetting, values_same};

/// A settings source shared by whoever needs to read or change it.
pub type SharedSettings = Rc<RefCell<dyn SettingsSource>>;

/// The terminal's settings, one handle for the plugin host's `setting` and `set_setting` and another for the settings
/// program, both over the same source.
#[derive(Clone)]
pub struct SettingsBridge {
    source: SharedSettings,
    applied: Option<Rc<RefCell<dyn FnMut()>>>,
}

impl SettingsBridge {
    /// A bridge over a source.
    #[must_use]
    pub fn new(source: SharedSettings) -> Self {
        Self {
            source,
            applied: None,
        }
    }

    /// A bridge over a source the bridge owns.
    #[must_use]
    pub fn over(source: impl SettingsSource + 'static) -> Self {
        Self::new(Rc::new(RefCell::new(source)))
    }

    /// What is called after a change was taken, for an application that applies its settings as they change (the text
    /// size, the theme) rather than when it next reads them.
    #[must_use]
    pub fn on_applied(mut self, applied: impl FnMut() + 'static) -> Self {
        self.applied = Some(Rc::new(RefCell::new(applied)));
        self
    }

    /// The source, for the application's own settings page.
    #[must_use]
    pub fn source(&self) -> SharedSettings {
        Rc::clone(&self.source)
    }

    fn setting(&self, key: &str) -> Option<UiSetting> {
        self.source
            .borrow()
            .settings()
            .iter()
            .find(|s| s.key == key)
            .cloned()
    }

    /// Sets a setting, as the source keeps it. Why it can't be set is the error: there is no such setting, it is only
    /// to read, the value is not one it takes, or the source did not keep it.
    pub fn change(&self, key: &str, value: &Value) -> Result<(), String> {
        let setting = self
            .setting(key)
            .ok_or_else(|| format!("no setting called {key}."))?;
        let kept = setting.coerce(value)?;
        let mut source = self.source.borrow_mut();
        source.set(key, kept.clone());
        let now = source.get(key);
        if !values_same(now.as_ref(), Some(&kept)) {
            return Err(format!("{key} was not kept by the settings."));
        }
        drop(source);
        if let Some(applied) = &self.applied {
            (applied.borrow_mut())();
        }
        Ok(())
    }

    /// The settings as the settings program shows them: every setting its kinds can show, with what it is now. A
    /// setting that is only to read, or of a kind the program has no way to edit (a list, a key chord, a secret), is
    /// left out. `None` when none are left.
    #[must_use]
    pub fn form(&self) -> Option<TuiSettingsForm> {
        let source = self.source.borrow();
        let mut form = TuiSettingsForm::default();
        for setting in source.settings() {
            let Some(kind) = tui_kind(setting) else {
                continue;
            };
            form.fields.push(TuiField {
                key: setting.key.clone(),
                title: setting.title.clone(),
                kind: kind.to_owned(),
                choices: setting.choices.clone(),
                help: setting.help.clone(),
                unset: String::new(),
                group: setting.group.clone(),
            });
            if let Some(value) = source
                .get(&setting.key)
                .and_then(|v| tui_value(setting, &v))
            {
                form.values.push((setting.key.clone(), value));
            }
        }
        (!form.fields.is_empty()).then_some(form)
    }

    /// One setting set from the settings program: a flag is a bool, a choice a text, a number a number, and a list of
    /// flags the text `a | b`. False when the settings did not take it.
    pub fn change_from_program(&self, key: &str, value: &Value) -> bool {
        let Some(setting) = self.setting(key) else {
            return false;
        };
        if tui_kind(&setting).is_none() {
            return false;
        }
        let value = match (setting.kind, value) {
            (SettingKind::Flags, Value::String(text)) => Value::Array(
                text.split('|')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(|part| Value::String(part.to_owned()))
                    .collect(),
            ),
            _ => value.clone(),
        };
        self.change(key, &value).is_ok()
    }
}

/// The kind of a field of the settings program for a setting, `None` for one it can't show.
fn tui_kind(setting: &UiSetting) -> Option<&'static str> {
    if setting.read_only {
        return None;
    }
    Some(match setting.kind {
        SettingKind::Flag => "flag",
        SettingKind::Choice | SettingKind::Cards => "choice",
        SettingKind::Number => "number",
        SettingKind::Whole => "whole",
        SettingKind::Text => "text",
        SettingKind::Flags => "flags",
        SettingKind::Vec
        | SettingKind::Pairs
        | SettingKind::List
        | SettingKind::Secret
        | SettingKind::Shortcut => return None,
    })
}

/// A value as the settings program takes it for a field.
fn tui_value(setting: &UiSetting, value: &Value) -> Option<Value> {
    match (setting.kind, value) {
        (SettingKind::Flags, Value::Array(items)) => Some(Value::String(
            items
                .iter()
                .filter_map(|item| item.as_str())
                .collect::<Vec<_>>()
                .join(" | "),
        )),
        (SettingKind::Flags, _) => None,
        (_, Value::Null) => None,
        (_, other) => Some(other.clone()),
    }
}

impl HostSettings for SettingsBridge {
    fn get(&self, key: &str) -> Option<Value> {
        self.source.borrow().get(key)
    }

    fn set(&mut self, key: &str, value: &Value) -> Result<(), String> {
        self.change(key, value)
    }

    fn save(&mut self) -> Result<(), String> {
        // The source keeps what it was told as it is told, see the module's words
        Ok(())
    }

    fn reload(&mut self) -> Result<bool, String> {
        let changed = self.source.borrow_mut().reload();
        if changed {
            if let Some(applied) = &self.applied {
                (applied.borrow_mut())();
            }
        }
        Ok(changed)
    }
}
