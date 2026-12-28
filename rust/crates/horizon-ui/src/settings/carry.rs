//! What somebody set, taken along to another computer, and what it would change there.
use super::model::{SettingKind, UiSetting, values_same};
use super::page::SettingsPage;
use horizon_hidl::Value;

/// What one setting would be if values of somewhere else were taken in.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingChange {
    pub key: String,
    pub value: Value,
    /// Its section on the page and its name there.
    pub group: String,
    pub title: String,
    /// Both as the page says them.
    pub was: String,
    pub becomes: String,
}

/// What [`SettingsPage::changes_by`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TakenAlong {
    /// In the order of the page.
    pub changes: Vec<SettingChange>,
    /// The names of the settings that can't be here what they were there, such as a font that isn't installed.
    pub not_here: Vec<String>,
}

fn goes_along(setting: &UiSetting) -> bool {
    !(setting.stays_here || setting.read_only || setting.buttons_only || setting.kind == SettingKind::Secret)
}

impl SettingsPage {
    /// Every setting that isn't as it comes, in the order of the page and with the section of its source. Nothing secret is among
    /// them and nothing that [stays here](UiSetting::stays_here).
    pub fn values_to_take_along(&self) -> Vec<(String, String, Value)> {
        let settings = self.settings().iter().filter(|setting| goes_along(setting) && self.is_modified(&setting.key));
        settings.filter_map(|setting| Some((self.source_section_of(&setting.key)?, setting.key.clone(), self.value_of(&setting.key)?.clone()))).collect()
    }

    /// What `values` would change here, by the keys of the settings. Nothing is changed yet, that does [`enter`](Self::enter) with
    /// each of them. What the page doesn't have or what stays here is passed over.
    pub fn changes_by(&self, values: &[(String, Value)]) -> TakenAlong {
        let mut found = TakenAlong::default();
        for setting in self.settings().iter().filter(|setting| goes_along(setting) && self.disabled_reason(&setting.key).is_none()) {
            let Some((_, value)) = values.iter().find(|(key, _)| *key == setting.key) else { continue };
            let Ok(value) = setting.coerce(value) else {
                found.not_here.push(setting.title.clone());
                continue;
            };
            let now = self.value_of(&setting.key);
            if values_same(now, Some(&value)) {
                continue;
            }
            let says = |value: Option<&Value>| value.and_then(|value| self.said_value(setting, value)).unwrap_or_else(|| "none".to_owned());
            found.changes.push(SettingChange {
                key: setting.key.clone(),
                group: setting.group.clone(),
                title: setting.title.clone(),
                was: says(now),
                becomes: says(Some(&value)),
                value,
            });
        }
        found
    }
}
