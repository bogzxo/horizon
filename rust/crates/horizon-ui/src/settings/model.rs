//! What a setting is: its description (`UiSetting`), the words a settings page says (`SettingsTexts`) and how a value
//! is checked and said. Port of `UISetting`, `SettingsTexts` and `SettingValues`.
use horizon_core::Color;
use horizon_hidl::{Value, write_value};

/// What sets a setting, `UIFormKind` of Horizon.UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingKind {
    /// A number box.
    Number,
    /// A number box that only takes whole numbers.
    Whole,
    /// A toggle.
    Flag,
    /// A text box, told about once typing has stopped.
    #[default]
    Text,
    /// A dropdown of its choices.
    Choice,
    /// A toggle a choice, the value is the list of the ones on.
    Flags,
    /// A number box a component, two of them unless it says how many.
    Vec,
    /// A list of key = value lines, an object of texts by text (`*.orig` as `csharp`).
    Pairs,
    /// A list of texts, a line each, globs to leave out say.
    List,
    /// A text box that shows a star a letter and won't copy out, for a key or a password.
    Secret,
    /// A single choice shown as cards.
    Cards,
    /// A key chord taken from the keyboard (rebinding), written as `Ctrl+Shift+Delete`.
    Shortcut,
}

impl SettingKind {
    /// A kind by the word a script or a file says it with, case ignored.
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word.trim().to_ascii_lowercase().as_str() {
            "number" => Self::Number,
            "whole" => Self::Whole,
            "flag" => Self::Flag,
            "text" => Self::Text,
            "choice" => Self::Choice,
            "flags" => Self::Flags,
            "vec" => Self::Vec,
            "pairs" => Self::Pairs,
            "list" => Self::List,
            "secret" => Self::Secret,
            "cards" => Self::Cards,
            "shortcut" | "key" => Self::Shortcut,
            _ => return None,
        })
    }
}

/// One setting as a settings page shows it: what it is, what sets it and the sentence that says what it does.
///
/// `buttons` are pressed beside what sets it, a `slider` has a number between its least and its most set with a
/// slider rather than typed, and a row that is `buttons_only` is its buttons and nothing else. A choice can have
/// `choice_labels` (what each of its `choices` says in the dropdown) and `choice_help` (a line under it saying what
/// the one picked does), both by the choices' order. `keywords` are other words for it, split by spaces, that a search
/// finds it by and the page never shows. A row that `depends_on` the key of a switch is faint while the switch is off.
/// A row that is `read_only` is a value to read, select and copy, never typed into. A row that is `advanced` goes
/// under its section's Advanced disclosure and remains searchable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiSetting {
    pub key: String,
    pub title: String,
    pub kind: SettingKind,
    pub help: String,
    pub group: String,
    pub choices: Vec<String>,
    pub least: f32,
    pub most: f32,
    pub step: f32,
    pub buttons: Vec<String>,
    pub slider: bool,
    pub buttons_only: bool,
    pub placeholder: String,
    pub unit: String,
    pub choice_labels: Vec<String>,
    pub choice_help: Vec<String>,
    pub keywords: String,
    pub depends_on: String,
    pub key_placeholder: String,
    pub value_placeholder: String,
    pub read_only: bool,
    pub advanced: bool,
    /// The most columns for compact swatch cards, zero uses the standard card layout.
    pub choice_card_columns: usize,
    /// How many components a `Vec` has, two when zero.
    pub components: usize,
    /// The colors of the choices, by their order. With them cards are small, each with its color and its name.
    pub choice_colors: Vec<Color>,
    /// What a number is taken times to be read and typed, one when zero. A share of 0.8 with 100 is 80, and `unit` says "%".
    pub shown_times: f32,
    /// The value `depends_on` has to have for the row to do anything, for one that isn't a switch.
    pub depends_value: String,
    /// It isn't shown at all while `depends_on` says that it does nothing. A search still finds it.
    pub goes_away: bool,
    /// It is only right on this computer or only for whoever uses it, so [`SettingsPage::values_to_take_along`] leaves it out.
    ///
    /// [`SettingsPage::values_to_take_along`]: super::page::SettingsPage::values_to_take_along
    pub stays_here: bool,
}

impl UiSetting {
    pub fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        kind: SettingKind,
        help: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            kind,
            help: help.into(),
            step: 1.0,
            ..Self::default()
        }
    }
    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }
    pub fn choices<S: Into<String>>(mut self, choices: impl IntoIterator<Item = S>) -> Self {
        self.choices = choices.into_iter().map(Into::into).collect();
        self
    }
    pub fn range(mut self, least: f32, most: f32) -> Self {
        self.least = least;
        self.most = most;
        self
    }
    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }
    pub fn slider(mut self) -> Self {
        self.slider = true;
        self
    }
    pub fn unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }
    /// A number that is read and typed in another unit than the one it is kept in: `shown(100.0, "%")` for a share, and
    /// `shown(1000.0, "ms")` for seconds. The range and the step stay in the unit it is kept in.
    pub fn shown(mut self, times: f32, unit: impl Into<String>) -> Self {
        self.shown_times = times;
        self.unit(unit)
    }
    pub fn choice_colors(mut self, colors: impl IntoIterator<Item = Color>) -> Self {
        self.choice_colors = colors.into_iter().collect();
        self
    }
    /// The row only does something while the choice `key` is `value`, and is faint while it is another one.
    pub fn depends_on_value(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.depends_value = value.into();
        self.depends_on(key)
    }
    /// The row is only there while the choice `key` is `value`, for one that means nothing to anybody else. A search still finds it.
    pub fn only_with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.goes_away = true;
        self.depends_on_value(key, value)
    }
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }
    pub fn buttons<S: Into<String>>(mut self, buttons: impl IntoIterator<Item = S>) -> Self {
        self.buttons = buttons.into_iter().map(Into::into).collect();
        self
    }
    pub fn buttons_only(mut self) -> Self {
        self.buttons_only = true;
        self
    }
    pub fn choice_labels<S: Into<String>>(mut self, labels: impl IntoIterator<Item = S>) -> Self {
        self.choice_labels = labels.into_iter().map(Into::into).collect();
        self
    }
    pub fn choice_help<S: Into<String>>(mut self, help: impl IntoIterator<Item = S>) -> Self {
        self.choice_help = help.into_iter().map(Into::into).collect();
        self
    }
    pub fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords = keywords.into();
        self
    }
    pub fn depends_on(mut self, key: impl Into<String>) -> Self {
        self.depends_on = key.into();
        self
    }
    pub fn pair_placeholders(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.key_placeholder = key.into();
        self.value_placeholder = value.into();
        self
    }
    /// For a folder, the name of a device and the like. A `Secret` stays here anyway.
    pub fn stays_here(mut self) -> Self {
        self.stays_here = true;
        self
    }
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    pub fn advanced(mut self) -> Self {
        self.advanced = true;
        self
    }
    pub fn card_columns(mut self, columns: usize) -> Self {
        self.choice_card_columns = columns;
        self
    }
    pub fn components(mut self, components: usize) -> Self {
        self.components = components;
        self
    }

    /// What a choice says in its dropdown, its label when it has one and otherwise the choice with a capital.
    pub fn label_of(&self, choice: &str) -> String {
        self.label_at(self.choices.iter().position(|c| c == choice), choice)
    }
    /// The line that says what a choice does, empty for a choice with none.
    pub fn help_of(&self, choice: &str) -> &str {
        self.help_at(self.choices.iter().position(|c| c == choice))
    }
    /// What the choice at a place in `choices` says, the choice with a capital when it has no label.
    pub fn label_at(&self, at: Option<usize>, choice: &str) -> String {
        match at.and_then(|at| self.choice_labels.get(at)) {
            Some(label) if !label.is_empty() => label.clone(),
            _ => capitalised(choice),
        }
    }
    /// The line of the choice at a place in `choices`, empty for none.
    pub fn help_at(&self, at: Option<usize>) -> &str {
        at.and_then(|at| self.choice_help.get(at))
            .map_or("", String::as_str)
    }

    fn times(&self) -> f32 {
        if self.shown_times > 0.0 { self.shown_times } else { 1.0 }
    }
    /// A number that is kept as it is read, in the unit the row shows.
    pub fn as_shown(&self, kept: f32) -> f32 {
        kept * self.times()
    }
    /// A number that was typed as it is kept.
    pub fn as_kept(&self, shown: f64) -> f64 {
        if self.shown_times > 0.0 {
            // What a person types has few places, and so has what is written into a file.
            (shown / f64::from(self.shown_times) * 1e6).round() / 1e6
        } else {
            shown
        }
    }
    /// How a number is written in a field, without its unit.
    pub fn number_text(&self, kept: f32) -> String {
        let places = if self.times() >= 10.0 { 1 } else { 3 };
        trim_number(self.as_shown(kept), places)
    }

    /// How many components a vector setting has.
    pub fn component_count(&self) -> usize {
        if self.components == 0 {
            2
        } else {
            self.components
        }
    }

    /// Whether a row of this kind goes in the column down the right of its sentence rather than under it.
    pub fn sideways(&self) -> bool {
        matches!(
            self.kind,
            SettingKind::Flag
                | SettingKind::Choice
                | SettingKind::Number
                | SettingKind::Whole
                | SettingKind::Text
                | SettingKind::Secret
                | SettingKind::Shortcut
        ) && self.buttons.is_empty()
            && !self.buttons_only
    }

    /// A number as the setting keeps it, between its least and its most when it has them and whole for a whole one.
    pub fn kept(&self, number: f32) -> f32 {
        let number = if self.most > self.least {
            number.clamp(self.least, self.most)
        } else {
            number
        };
        if self.kind == SettingKind::Whole {
            number.round()
        } else {
            number
        }
    }

    /// A value as this setting keeps it, or why it can't be one: the checks a change goes through before it is told to
    /// whoever has the settings. Numbers are clamped (whole for a whole one), choices must be one of the choices
    /// (found whatever the case), lists and pairs are trimmed and cleaned the way a person typing them means.
    pub fn coerce(&self, value: &Value) -> Result<Value, String> {
        if self.read_only {
            return Err(format!("{} is read-only", self.title));
        }
        match self.kind {
            SettingKind::Flag => match value {
                Value::Bool(_) => Ok(value.clone()),
                Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
                    "true" | "on" | "yes" => Ok(Value::Bool(true)),
                    "false" | "off" | "no" => Ok(Value::Bool(false)),
                    _ => Err(format!("{text:?} isn't a boolean")),
                },
                other => Err(format!("{} isn't a boolean", write_value(other))),
            },
            SettingKind::Number | SettingKind::Whole => {
                let number = match value {
                    Value::Number(n) => *n as f32,
                    Value::String(text) => text
                        .trim()
                        .parse::<f32>()
                        .map_err(|_| format!("{text:?} isn't a number"))?,
                    other => return Err(format!("{} isn't a number", write_value(other))),
                };
                if !number.is_finite() {
                    return Err("a number must be finite".to_owned());
                }
                Ok(Value::Number(f64::from(self.kept(number))))
            }
            SettingKind::Text | SettingKind::Secret => match value {
                Value::String(_) => Ok(value.clone()),
                Value::Number(n) => Ok(Value::String(write_value(&Value::Number(*n)))),
                Value::Bool(b) => Ok(Value::String(b.to_string())),
                Value::Null => Ok(Value::String(String::new())),
                other => Err(format!("{} isn't text", write_value(other))),
            },
            SettingKind::Shortcut => match value {
                Value::String(text) if text.trim().is_empty() => Ok(Value::String(String::new())),
                Value::String(text) => crate::commands::tidy_shortcut(text)
                    .map(Value::String)
                    .ok_or_else(|| format!("{text:?} isn't a key")),
                other => Err(format!("{} isn't a key", write_value(other))),
            },
            SettingKind::Choice | SettingKind::Cards => {
                let Value::String(text) = value else {
                    return Err(format!("{} isn't a valid option", write_value(value)));
                };
                if self.choices.is_empty() {
                    return Ok(value.clone());
                }
                self.choices
                    .iter()
                    .find(|c| c.as_str() == text)
                    .or_else(|| self.choices.iter().find(|c| c.eq_ignore_ascii_case(text)))
                    .map(|c| Value::String(c.clone()))
                    .ok_or_else(|| format!("{text:?} isn't a valid option"))
            }
            SettingKind::Flags => {
                let Value::Array(items) = value else {
                    return Err(format!("{} isn't a list", write_value(value)));
                };
                let mut on = Vec::new();
                for item in items {
                    let Value::String(text) = item else {
                        return Err(format!("{} isn't a valid option", write_value(item)));
                    };
                    let found = self
                        .choices
                        .iter()
                        .position(|c| c.eq_ignore_ascii_case(text))
                        .ok_or_else(|| format!("{text:?} isn't a valid option"))?;
                    on.push(found);
                }
                on.sort_unstable();
                on.dedup();
                Ok(Value::Array(
                    on.into_iter()
                        .map(|at| Value::String(self.choices[at].clone()))
                        .collect(),
                ))
            }
            SettingKind::Vec => {
                let numbers: Vec<f32> = match value {
                    Value::Vector(v) => v.clone(),
                    Value::Array(items) => items
                        .iter()
                        .map(|item| item.as_f64().map(|n| n as f32))
                        .collect::<Option<_>>()
                        .ok_or_else(|| "a vector consists of numbers".to_owned())?,
                    other => return Err(format!("{} isn't a vector", write_value(other))),
                };
                if numbers.len() != self.component_count() {
                    return Err(format!(
                        "expected a vector of {} numbers, got {}",
                        self.component_count(),
                        numbers.len()
                    ));
                }
                if numbers.iter().any(|n| !n.is_finite()) {
                    return Err("a number must be finite".to_owned());
                }
                Ok(Value::Vector(
                    numbers.into_iter().map(|n| self.kept(n)).collect(),
                ))
            }
            SettingKind::List => match value {
                Value::Array(_) => Ok(list_value(list_items(Some(value)))),
                Value::String(line) => Ok(parse_list_line(line)),
                other => Err(format!("{} isn't a list", write_value(other))),
            },
            SettingKind::Pairs => match value {
                Value::Object(_) => Ok(pairs_value(pairs_of(Some(value)))),
                Value::String(line) => Ok(parse_pairs_line(line)),
                other => Err(format!("{} isn't a list of pairs", write_value(other))),
            },
        }
    }
}

/// A choice as a person reads it, its first letter a capital and its underscores spaces, "solarized_dark" as
/// "Solarized dark".
pub fn capitalised(choice: &str) -> String {
    let spaced = choice.replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        _ => spaced,
    }
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => write_value(other),
    }
}

/// The items of a list value in order, nothing for a value that isn't a list (`UIFormList.Of`).
pub fn list_items(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items.iter().map(text_of).collect(),
        _ => Vec::new(),
    }
}
/// The items as a value, trimmed, the empty ones left out and each kept once (`UIFormList.Value`).
pub fn list_value(items: impl IntoIterator<Item = String>) -> Value {
    let mut kept: Vec<String> = Vec::new();
    for item in items {
        let item = item.trim().to_owned();
        if !item.is_empty() && !kept.contains(&item) {
            kept.push(item);
        }
    }
    Value::Array(kept.into_iter().map(Value::String).collect())
}
/// The items on one line the way a form shows them, `**/bin, **/obj`.
pub fn list_line(value: Option<&Value>) -> String {
    list_items(value).join(", ")
}
/// A line of items read back, each between commas.
pub fn parse_list_line(line: &str) -> Value {
    list_value(line.split(',').map(str::to_owned))
}

/// The pairs of an object value in the order it has them (`UIFormPairs.Of`).
pub fn pairs_of(value: Option<&Value>) -> Vec<(String, String)> {
    match value {
        Some(Value::Object(entries)) => entries
            .iter()
            .map(|(key, item)| (key.clone(), text_of(item)))
            .collect(),
        _ => Vec::new(),
    }
}
/// The pairs as a value, the last of two with the same key winning and the ones with no key left out.
pub fn pairs_value(pairs: impl IntoIterator<Item = (String, String)>) -> Value {
    let mut entries: Vec<(String, Value)> = Vec::new();
    for (key, value) in pairs {
        let named = key.trim().to_owned();
        if named.is_empty() {
            continue;
        }
        let value = Value::String(value.trim().to_owned());
        match entries.iter_mut().find(|(k, _)| *k == named) {
            Some(existing) => existing.1 = value,
            None => entries.push((named, value)),
        }
    }
    Value::Object(entries)
}
/// The pairs on one line, `*.orig = csharp, *.log = plaintext`.
pub fn pairs_line(value: Option<&Value>) -> String {
    pairs_of(value)
        .into_iter()
        .map(|(key, value)| format!("{key} = {value}"))
        .collect::<Vec<_>>()
        .join(", ")
}
/// A line of pairs read back, each pair between commas and its key before the first equals sign.
pub fn parse_pairs_line(line: &str) -> Value {
    pairs_value(line.split(',').filter(|part| !part.is_empty()).map(|part| {
        match part.split_once('=') {
            Some((key, value)) => (key.to_owned(), value.to_owned()),
            None => (part.to_owned(), String::new()),
        }
    }))
}

/// Whether two values are the same, by how they are written (`SettingValues.Same`).
pub fn values_same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => write_value(a) == write_value(b),
        _ => false,
    }
}

/// A value in a few words for a list of settings: the label of a choice, `on` and `off`, a number with its unit, and a short
/// text as it is. Nothing for a secret, an empty value and what has more than one part.
#[must_use]
pub fn in_words(setting: &UiSetting, value: &Value) -> String {
    const LONG: usize = 40;
    match value {
        _ if setting.kind == SettingKind::Secret => String::new(),
        Value::Bool(is_on) => if *is_on { "on" } else { "off" }.to_owned(),
        Value::Number(number) => said(setting, *number as f32),
        Value::String(text) if matches!(setting.kind, SettingKind::Choice | SettingKind::Cards) => setting.label_of(text),
        Value::String(text) if text.chars().count() <= LONG => text.trim().to_owned(),
        _ => String::new(),
    }
}

/// How a slider's number is written, a share as a percentage, seconds as milliseconds under one, and anything else as
/// it is with its unit after (`SettingRow.Said`).
pub fn said(setting: &UiSetting, number: f32) -> String {
    if setting.shown_times > 0.0 {
        return format!("{} {}", setting.number_text(number), setting.unit);
    }
    if setting.unit == "s" {
        return if number < 1.0 {
            format!("{:.0} ms", number * 1000.0)
        } else {
            format!("{} s", trim_number(number, 1))
        };
    }
    if setting.least == 0.0 && setting.most == 1.0 && setting.unit.is_empty() {
        return format!("{:.0}%", number * 100.0);
    }
    let written = if setting.step >= 1.0 {
        format!("{number:.0}")
    } else {
        trim_number(number, 2)
    };
    match setting.unit.as_str() {
        "" => written,
        "×" => format!("{written}×"),
        unit => format!("{written} {unit}"),
    }
}

/// A number with at most `places` decimals and no trailing zeros, the "0.##" of the C# page.
pub fn trim_number(number: f32, places: usize) -> String {
    let mut text = format!("{number:.places$}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" { "0".to_owned() } else { text }
}

/// The part a section is in, what its name says before the dot ("Editor" of "Editor · Text"), `general` for none.
pub fn part_of(group: &str, general: &str) -> String {
    part_name(group, general).to_owned()
}

/// The same without a copy of the name.
pub(super) fn part_name<'a>(group: &'a str, general: &'a str) -> &'a str {
    let named = if group.is_empty() { general } else { group };
    named.split_once(" · ").map_or(named, |(part, _)| part)
}

/// Whether a section is in a part, its name the part's with " · " after it, or the part's name alone.
pub fn in_part(group: &str, part: &str) -> bool {
    group
        .strip_prefix(part)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(" · "))
}

/// Everything a settings page says of its own, in English unless a program gives it its own words. A name in braces is
/// filled in: `{value}` with what a reset puts back, `{count}` with how many, `{section}` and `{part}` with a name,
/// `{query}` with what was typed, `{least}` and `{most}` with a number's ends.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsTexts {
    pub title: String,
    pub search_placeholder: String,
    pub commonly_used: String,
    pub filter_common: String,
    pub reset_to_default: String,
    pub reset_to: String,
    pub on: String,
    pub off: String,
    pub general: String,
    pub advanced: String,
    pub reset_section_one: String,
    pub reset_section_many: String,
    pub reset_part_one: String,
    pub reset_part_many: String,
    pub reset_all: String,
    pub filter: String,
    pub filter_tooltip: String,
    pub filter_modified: String,
    /// How many settings a section has, and how many of them aren't as they come.
    pub section_one: String,
    pub section_many: String,
    pub differs_one: String,
    pub differs_many: String,
    pub filter_id: String,
    pub filter_section: String,
    pub clear_tooltip: String,
    pub close_tooltip: String,
    pub nothing_found: String,
    pub clear_search: String,
    pub found_one: String,
    pub found_many: String,
    pub reset_setting: String,
    pub copy_id: String,
    pub copy_line: String,
    pub copy_value: String,
    pub between: String,
    pub nothing_to_pick: String,
    pub add_item: String,
    pub pair_key: String,
    pub pair_value: String,
    pub edit_item: String,
    pub remove_item: String,
    pub pair_ok: String,
    pub pair_cancel: String,
    pub reset_all_title: String,
    pub reset_all_text_one: String,
    pub reset_all_text_many: String,
    pub reset_all_yes: String,
    pub reset_all_no: String,
    pub press_a_key: String,
    pub clear_key: String,
}

/// What a reset says when nobody knows what it puts back.
pub const RESET_TO_DEFAULT: &str = "Reset to default";

impl Default for SettingsTexts {
    fn default() -> Self {
        let s = |text: &str| text.to_owned();
        Self {
            title: s("Settings"),
            search_placeholder: s("Search settings"),
            commonly_used: s("Commonly used"),
            filter_common: s("Commonly used settings"),
            reset_to_default: s(RESET_TO_DEFAULT),
            reset_to: s("Reset to {value}"),
            on: s("On"),
            off: s("Off"),
            general: s("General"),
            advanced: s("Advanced"),
            reset_section_one: s("Reset {count} setting in {section}"),
            reset_section_many: s("Reset {count} settings in {section}"),
            reset_part_one: s("Reset {count} change in {part}"),
            reset_part_many: s("Reset {count} changes in {part}"),
            reset_all: s("Reset all settings..."),
            filter: s("Filter"),
            filter_tooltip: s("Filter settings"),
            filter_modified: s("Modified settings"),
            section_one: s("{count} setting"),
            section_many: s("{count} settings"),
            differs_one: s("{count} of {total} differs from the default"),
            differs_many: s("{count} of {total} differ from the default"),
            filter_id: s("Setting by ID"),
            filter_section: s("Settings in a section"),
            clear_tooltip: s("Clear Search"),
            close_tooltip: s("Close Settings"),
            nothing_found: s("No settings match \"{query}\""),
            clear_search: s("Clear the Search"),
            found_one: s("{count} setting found"),
            found_many: s("{count} settings found"),
            reset_setting: s("Reset setting"),
            copy_id: s("Copy Setting ID"),
            copy_line: s("Copy as HIDL"),
            copy_value: s("Copy Value"),
            between: s("Range: {least} to {most}"),
            nothing_to_pick: s("no options"),
            add_item: s("Add Item"),
            pair_key: s("Item"),
            pair_value: s("Value"),
            edit_item: s("Edit Item"),
            remove_item: s("Remove Item"),
            pair_ok: s("OK"),
            pair_cancel: s("Cancel"),
            reset_all_title: s("Reset all settings?"),
            reset_all_text_one: s("Resets {count} setting to its default value."),
            reset_all_text_many: s("Resets {count} settings to their default values."),
            reset_all_yes: s("Reset All"),
            reset_all_no: s("Cancel"),
            press_a_key: s("Press the new shortcut"),
            clear_key: s("Remove Shortcut"),
        }
    }
}

impl SettingsTexts {
    /// A text with the names in braces filled in.
    pub fn fill(text: &str, filled: &[(&str, &str)]) -> String {
        let mut text = text.to_owned();
        for (name, value) in filled {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }

    /// One of two texts by a count, the one for one or the one for more, with `{count}` and the rest filled in.
    pub fn counted(one: &str, many: &str, count: usize, filled: &[(&str, &str)]) -> String {
        let text = Self::fill(if count == 1 { one } else { many }, filled);
        Self::fill(&text, &[("count", &count.to_string())])
    }

    /// What the head of a section says of its `total` settings, of which `changed` aren't as they come.
    pub fn section(&self, changed: usize, total: usize) -> String {
        if changed == 0 {
            return Self::counted(&self.section_one, &self.section_many, total, &[]);
        }
        let filled = [("total", &*total.to_string())];
        Self::counted(&self.differs_one, &self.differs_many, changed, &filled)
    }

    /// How many a search found, "3 settings found".
    pub fn found(&self, count: usize) -> String {
        Self::counted(&self.found_one, &self.found_many, count, &[])
    }
}
