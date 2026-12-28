//! The settings a graphics menu offers, staged until the game applies them.
//!
//! Port of the 2D half of `Horizon.Graphics.Settings.GraphicsSetting`, `GraphicsPreset` and `GraphicsSettings`.
//! A [`Setting`] has the value the game is *running* and, while the player edits, the value *requested*; the two differ
//! only while a change is staged ([`Setting::pending`]). Nothing here touches a window or a device, so it is the same
//! on every target and testable without either. Values are `f32` for every kind, as in C#: a toggle is 0 or 1 and a
//! choice is an index.
//!
//! Where C# applies a live change through a callback the moment it is made, a setting here only stages: the game
//! sees the whole edit at once as [`Settings::pending`], applies it, and tells the settings what happened with
//! [`Settings::commit`] (it took) or [`Settings::revert`] (it did not). That is what lets the menu offer Apply,
//! Discard and a way back after a display change that the player cannot see.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// What a setting's value means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 0 or 1.
    Toggle,
    /// An index into the choices.
    Choice,
    /// A number from `min` to `max` in steps of `step`.
    Range,
}

/// How a line of [`Fact`] reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Neutral,
    Good,
    Warning,
    Error,
}

/// One line of what the game is really doing (the resolution it runs, the scale it ended up with and why).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

impl Fact {
    pub fn new(label: impl Into<String>, value: impl Into<String>, tone: Tone) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            tone,
        }
    }
}

/// Why a value can't be asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// No setting with this id.
    Unknown(String),
    /// The whole setting is off (the monitor row on a window that can't tell its monitors).
    Unavailable { label: String, reason: String },
    /// One choice is off.
    Choice {
        label: String,
        choice: String,
        reason: String,
    },
    /// The value is not a number.
    NotFinite(String),
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(id) => write!(f, "Unknown graphics setting {id}."),
            Self::Unavailable { label, reason } => write!(f, "{label}: {reason}"),
            Self::Choice {
                label,
                choice,
                reason,
            } => write!(f, "{label}, {choice}: {reason}"),
            Self::NotFinite(label) => write!(f, "{label}: not a number."),
        }
    }
}

impl std::error::Error for Rejection {}

/// One option of the menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub id: String,
    pub label: String,
    /// The menu section (Display, Render scale).
    pub group: String,
    pub kind: Kind,
    pub choices: Vec<String>,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    /// One line on what the option does.
    pub description: String,
    /// Digits after the point of a range.
    pub decimals: usize,
    /// Written after a range's value (`%`, `px`).
    pub unit: String,
    /// Why the whole option can't be changed now.
    pub unavailable: Option<String>,
    /// Why one choice can't be picked, by index. The running choice is always selectable.
    pub choice_unavailable: Vec<Option<String>>,
    /// Whether a change takes effect on its own when applied (every 2D row does; one that needs the program started
    /// again says `false` and the menu words it "on next start").
    pub live: bool,
    default: f32,
    running: f32,
    requested: Option<f32>,
}

impl Setting {
    fn make(id: &str, label: &str, group: &str, kind: Kind, running: f32) -> Self {
        Self {
            id: id.to_owned(),
            label: label.to_owned(),
            group: group.to_owned(),
            kind,
            choices: Vec::new(),
            min: 0.0,
            max: 1.0,
            step: 1.0,
            description: String::new(),
            decimals: 2,
            unit: String::new(),
            unavailable: None,
            choice_unavailable: Vec::new(),
            live: true,
            default: running,
            running,
            requested: None,
        }
    }

    pub fn toggle(id: &str, label: &str, group: &str, running: bool) -> Self {
        Self::make(id, label, group, Kind::Toggle, if running { 1.0 } else { 0.0 })
    }

    pub fn choice<S: Into<String>>(
        id: &str,
        label: &str,
        group: &str,
        choices: impl IntoIterator<Item = S>,
        running: usize,
    ) -> Self {
        let choices: Vec<String> = choices.into_iter().map(Into::into).collect();
        let last = choices.len().saturating_sub(1);
        let mut setting = Self::make(id, label, group, Kind::Choice, running.min(last) as f32);
        setting.max = last as f32;
        setting.choice_unavailable = vec![None; choices.len()];
        setting.choices = choices;
        setting
    }

    pub fn range(
        id: &str,
        label: &str,
        group: &str,
        min: f32,
        max: f32,
        step: f32,
        running: f32,
    ) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        let step = if step.is_finite() && step > 0.0 {
            step
        } else {
            1.0
        };
        let mut setting = Self::make(id, label, group, Kind::Range, running);
        (setting.min, setting.max, setting.step) = (min, max, step);
        setting.running = setting.normalize(running);
        setting.default = setting.running;
        setting
    }

    pub fn describe(mut self, text: &str) -> Self {
        self.description = text.to_owned();
        self
    }

    pub fn with_unit(mut self, unit: &str, decimals: usize) -> Self {
        self.unit = unit.to_owned();
        self.decimals = decimals;
        self
    }

    pub fn with_default(mut self, default: f32) -> Self {
        self.default = self.normalize(default);
        self
    }

    pub fn unavailable_because(mut self, reason: &str) -> Self {
        self.unavailable = Some(reason.to_owned());
        self
    }

    pub fn choice_unavailable_because(mut self, index: usize, reason: &str) -> Self {
        if let Some(slot) = self.choice_unavailable.get_mut(index) {
            *slot = Some(reason.to_owned());
        }
        self
    }

    pub fn default_value(&self) -> f32 {
        self.default
    }

    /// What the game is doing now.
    pub fn running(&self) -> f32 {
        self.running
    }

    /// What was asked for: the staged value, otherwise what is running.
    pub fn requested(&self) -> f32 {
        self.requested.unwrap_or(self.running)
    }

    /// A change that is staged and not yet applied.
    pub fn pending(&self) -> bool {
        self.requested.is_some_and(|value| value != self.running)
    }

    pub fn is_on(&self) -> bool {
        self.requested() >= 0.5
    }

    pub fn requested_index(&self) -> usize {
        self.requested().round().max(0.0) as usize
    }

    pub fn running_index(&self) -> usize {
        self.running.round().max(0.0) as usize
    }

    pub fn requested_text(&self) -> String {
        self.display(self.requested())
    }

    pub fn running_text(&self) -> String {
        self.display(self.running)
    }

    /// Rounds and clamps a value into what this option takes.
    pub fn normalize(&self, value: f32) -> f32 {
        if !value.is_finite() {
            return self.default;
        }
        match self.kind {
            Kind::Toggle => {
                if value >= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            Kind::Choice => value.round().clamp(0.0, self.choices.len().saturating_sub(1) as f32),
            Kind::Range => {
                let snapped = ((value - self.min) / self.step).round() * self.step + self.min;
                // A step that does not divide the span leaves the top out of reach; the top itself is always allowed.
                snapped.clamp(self.min, self.max)
            }
        }
    }

    /// Why `value` can't be asked for now, `None` when it can.
    pub fn rejection(&self, value: f32) -> Option<Rejection> {
        if !value.is_finite() {
            return Some(Rejection::NotFinite(self.label.clone()));
        }
        let value = self.normalize(value);
        if value == self.running {
            return None;
        }
        if let Some(reason) = &self.unavailable {
            return Some(Rejection::Unavailable {
                label: self.label.clone(),
                reason: reason.clone(),
            });
        }
        if self.kind == Kind::Choice {
            let index = value as usize;
            if let Some(Some(reason)) = self.choice_unavailable.get(index) {
                return Some(Rejection::Choice {
                    label: self.label.clone(),
                    choice: self.choices.get(index).cloned().unwrap_or_default(),
                    reason: reason.clone(),
                });
            }
        }
        None
    }

    /// The text of a value of this setting.
    pub fn display(&self, value: f32) -> String {
        match self.kind {
            Kind::Toggle => (if value >= 0.5 { "On" } else { "Off" }).to_owned(),
            Kind::Choice => self
                .choices
                .get(self.normalize(value) as usize)
                .cloned()
                .unwrap_or_default(),
            Kind::Range => format!("{:.*}{}", self.decimals, value, self.unit),
        }
    }

    /// Replaces what the game is running, as the game reports it. A staged value the game has now reached stops being
    /// pending; one it has not stays staged.
    pub fn set_running(&mut self, value: f32) -> bool {
        let value = self.normalize(value);
        if value == self.running {
            return false;
        }
        self.running = value;
        if self.requested == Some(value) {
            self.requested = None;
        }
        true
    }

    /// Replaces the value the setting returns to on a reset.
    pub fn set_default(&mut self, value: f32) {
        self.default = self.normalize(value);
    }
}

/// A named set of values. Each entry lists candidates in order of preference and the first one the game accepts is
/// used.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub description: String,
    pub values: Vec<(String, Vec<f32>)>,
}

impl Preset {
    pub fn new(name: &str, description: &str) -> Self {
        Self {
            name: name.to_owned(),
            description: description.to_owned(),
            values: Vec::new(),
        }
    }

    pub fn with(mut self, id: &str, candidates: &[f32]) -> Self {
        self.values.retain(|(existing, _)| existing != id);
        self.values.push((id.to_owned(), candidates.to_vec()));
        self
    }
}

/// The options of a graphics menu, the presets, and what is staged.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    items: Vec<Setting>,
    presets: Vec<Preset>,
    chosen_saved: BTreeSet<String>,
    chosen_preset: Option<String>,
    preset_rejection: Option<String>,
    version: u64,
}

impl Settings {
    /// Settings from rows. A repeated id, or an id with `;`, `=` or white space (it could not be saved), is an error.
    pub fn new(items: Vec<Setting>, presets: Vec<Preset>) -> Result<Self, String> {
        for (at, item) in items.iter().enumerate() {
            if item.id.is_empty() || item.id.contains([';', '=', ' ', '\t', '\r', '\n']) {
                return Err(format!(
                    "An ID can't be empty or contain ';', '=' or whitespace: '{}'.",
                    item.id
                ));
            }
            if items[..at].iter().any(|other| other.id == item.id) {
                return Err(format!("Duplicate setting ID {}.", item.id));
            }
            if item.kind == Kind::Choice && item.choices.is_empty() {
                return Err(format!("{} needs at least one option.", item.id));
            }
        }
        for (at, preset) in presets.iter().enumerate() {
            if presets[..at]
                .iter()
                .any(|other| other.name.eq_ignore_ascii_case(&preset.name))
            {
                return Err(format!("Duplicate preset {}.", preset.name));
            }
        }
        Ok(Self {
            items,
            presets,
            chosen_saved: BTreeSet::new(),
            chosen_preset: None,
            preset_rejection: None,
            version: 0,
        })
    }

    pub fn items(&self) -> &[Setting] {
        &self.items
    }

    pub fn presets(&self) -> &[Preset] {
        &self.presets
    }

    /// Bumped by every change, for a menu that reads again when it moved.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn get(&self, id: &str) -> Option<&Setting> {
        self.items.iter().find(|setting| setting.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Setting> {
        self.items.iter_mut().find(|setting| setting.id == id)
    }

    /// The sections in the order they first appear.
    pub fn groups(&self) -> Vec<&str> {
        let mut groups: Vec<&str> = Vec::new();
        for item in &self.items {
            if !groups.contains(&item.group.as_str()) {
                groups.push(&item.group);
            }
        }
        groups
    }

    pub fn in_group<'a>(&'a self, group: &'a str) -> impl Iterator<Item = &'a Setting> + 'a {
        self.items.iter().filter(move |setting| setting.group == group)
    }

    /// Whether something is staged.
    pub fn has_pending(&self) -> bool {
        self.items.iter().any(Setting::pending)
    }

    /// The staged changes: id and the requested value.
    pub fn pending(&self) -> Vec<(&str, f32)> {
        self.items
            .iter()
            .filter(|setting| setting.pending())
            .map(|setting| (setting.id.as_str(), setting.requested()))
            .collect()
    }

    fn bump(&mut self) {
        self.version += 1;
    }

    /// Asks for a value. Nothing changes and the reason comes back when the value is unavailable.
    pub fn stage(&mut self, id: &str, value: f32) -> Result<(), Rejection> {
        let setting = self
            .get(id)
            .ok_or_else(|| Rejection::Unknown(id.to_owned()))?;
        if let Some(rejection) = setting.rejection(value) {
            return Err(rejection);
        }
        let value = setting.normalize(value);
        if value == setting.requested() {
            return Ok(());
        }
        let setting = self.get_mut(id).expect("checked above");
        setting.requested = (value != setting.running).then_some(value);
        self.chosen_preset = None;
        self.bump();
        Ok(())
    }

    /// Moves one step, or to the next choice that can be picked (toggles and choices wrap). `false` at the end of a
    /// range or when nothing else can be picked.
    pub fn nudge(&mut self, id: &str, direction: i32) -> bool {
        let Some(setting) = self.get(id) else {
            return false;
        };
        if direction == 0 {
            return false;
        }
        let direction = direction.signum();
        let next = match setting.kind {
            Kind::Toggle => Some(if setting.is_on() { 0.0 } else { 1.0 }),
            Kind::Choice => {
                let count = setting.choices.len() as i32;
                let current = setting.requested_index() as i32;
                (1..count)
                    .map(|i| (current + direction * i).rem_euclid(count))
                    .find(|&index| setting.rejection(index as f32).is_none())
                    .map(|index| index as f32)
            }
            Kind::Range => {
                let next = setting.normalize(setting.requested() + direction as f32 * setting.step);
                (next != setting.requested()).then_some(next)
            }
        };
        next.is_some_and(|value| self.stage(id, value).is_ok())
    }

    /// Drops every staged value.
    pub fn revert(&mut self) {
        for setting in &mut self.items {
            setting.requested = None;
        }
        self.chosen_preset = None;
        self.bump();
    }

    /// Stages the values the game started with. Rows whose default is not allowed now stay as they are.
    pub fn reset_to_defaults(&mut self) -> Vec<Rejection> {
        let wanted: Vec<(String, f32)> = self
            .items
            .iter()
            .map(|setting| (setting.id.clone(), setting.default))
            .collect();
        let mut failed = Vec::new();
        for (id, value) in wanted {
            if let Err(rejection) = self.stage(&id, value) {
                failed.push(rejection);
            }
        }
        self.chosen_preset = None;
        self.bump();
        failed
    }

    /// The game applied what was staged: it is running now. `ids` limits it to those rows (the rest stay staged).
    pub fn commit(&mut self, ids: Option<&[&str]>) {
        for setting in &mut self.items {
            if ids.is_some_and(|ids| !ids.contains(&setting.id.as_str())) {
                continue;
            }
            if let Some(value) = setting.requested.take() {
                setting.running = value;
            }
        }
        self.bump();
    }

    /// Reports what the game is running, as read back from it. Staged values are kept unless the game reached them.
    pub fn sync_running(&mut self, values: &[(&str, f32)]) -> bool {
        let mut changed = false;
        for &(id, value) in values {
            if let Some(setting) = self.get_mut(id) {
                changed |= setting.set_running(value);
            }
        }
        if changed {
            self.bump();
        }
        changed
    }

    /// Makes one row unavailable, or available again with `None`.
    pub fn set_unavailable(&mut self, id: &str, reason: Option<&str>) -> bool {
        match self.get_mut(id) {
            Some(setting) if setting.unavailable.as_deref() != reason => {
                setting.unavailable = reason.map(str::to_owned);
                self.bump();
                true
            }
            _ => false,
        }
    }

    /// Makes one choice of a choice row unavailable, or available again with `None`.
    pub fn set_choice_unavailable(&mut self, id: &str, index: usize, reason: Option<&str>) -> bool {
        match self.get_mut(id) {
            Some(setting) => {
                let Some(slot) = setting.choice_unavailable.get_mut(index) else {
                    return false;
                };
                if slot.as_deref() != reason {
                    *slot = reason.map(str::to_owned);
                    self.bump();
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    /// Replaces the choices of a row (the resolutions of the monitor just picked), keeping the staged choice by name
    /// when it is still there and the running one by name otherwise. Returns whether the staged choice was lost.
    pub fn set_choices<S: Into<String>>(
        &mut self,
        id: &str,
        choices: impl IntoIterator<Item = S>,
        running: Option<&str>,
    ) -> bool {
        let choices: Vec<String> = choices.into_iter().map(Into::into).collect();
        let Some(setting) = self.get_mut(id) else {
            return false;
        };
        if choices.is_empty() || setting.kind != Kind::Choice {
            return false;
        }
        let staged = setting
            .requested
            .and_then(|value| setting.choices.get(value as usize).cloned());
        let run = running
            .map(str::to_owned)
            .or_else(|| setting.choices.get(setting.running as usize).cloned());
        setting.choices = choices;
        setting.choice_unavailable = vec![None; setting.choices.len()];
        setting.max = setting.choices.len().saturating_sub(1) as f32;
        let find = |name: &Option<String>, list: &[String]| {
            name.as_ref()
                .and_then(|name| list.iter().position(|choice| choice == name))
        };
        setting.running = find(&run, &setting.choices).unwrap_or(0) as f32;
        setting.default = setting.default.min(setting.max);
        let lost = staged.is_some() && find(&staged, &setting.choices).is_none();
        setting.requested = find(&staged, &setting.choices)
            .map(|index| index as f32)
            .filter(|value| *value != setting.running);
        self.bump();
        lost
    }

    // ---- presets ------------------------------------------------------------------------------------------------

    fn choose(setting: &Setting, candidates: &[f32]) -> Option<f32> {
        candidates
            .iter()
            .copied()
            .find(|&candidate| setting.rejection(candidate).is_none())
            .map(|candidate| setting.normalize(candidate))
    }

    /// Asks for every value of a preset. Returns the ids it had to skip because nothing was available.
    pub fn apply_preset(&mut self, name: &str) -> Result<Vec<String>, String> {
        let preset = self
            .presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(name))
            .cloned()
            .ok_or_else(|| format!("Unknown preset {name}."))?;
        self.preset_rejection = None;
        let mut skipped = Vec::new();
        for (id, candidates) in &preset.values {
            let chosen = self
                .get(id)
                .and_then(|setting| Self::choose(setting, candidates));
            match chosen {
                Some(value) if self.stage(id, value).is_ok() => {}
                _ => skipped.push(id.clone()),
            }
        }
        if !skipped.is_empty() {
            self.preset_rejection = Some(format!(
                "{}: no option available for {}.",
                preset.name,
                skipped.join(", ")
            ));
            self.chosen_preset = None;
        } else {
            self.chosen_preset = Some(preset.name);
        }
        self.bump();
        Ok(skipped)
    }

    /// Clears the last partial-preset rejection message (e.g. after a player edit, discard, or reset).
    pub fn clear_preset_rejection(&mut self) {
        if self.preset_rejection.take().is_some() {
            self.bump();
        }
    }

    /// Why the last preset could not be staged whole.
    pub fn preset_rejection(&self) -> Option<&str> {
        self.preset_rejection.as_deref()
    }

    fn matches(&self, preset: &Preset, value: impl Fn(&Setting) -> f32) -> bool {
        preset.values.iter().all(|(id, candidates)| {
            let Some(setting) = self.get(id) else {
                return true;
            };
            match Self::choose(setting, candidates) {
                Some(wanted) => wanted == setting.normalize(value(setting)),
                None => true,
            }
        })
    }

    /// The preset whose usable entries match what was asked for, `None` for a custom mix.
    /// When the player explicitly chose a preset and nothing changed since, that preset wins over
    /// an earlier preset whose values happen to overlap (matching C# `ShownPreset`).
    pub fn active_preset(&self) -> Option<&Preset> {
        if let Some(name) = &self.chosen_preset
            && let Some(chosen) = self.presets.iter().find(|preset| &preset.name == name)
            && self.matches(chosen, Setting::requested)
        {
            return Some(chosen);
        }
        self.presets
            .iter()
            .find(|preset| self.matches(preset, Setting::requested))
    }

    /// The preset whose usable entries are all running now.
    pub fn running_preset(&self) -> Option<&Preset> {
        self.presets
            .iter()
            .find(|preset| self.matches(preset, Setting::running))
    }

    // ---- saving -------------------------------------------------------------------------------------------------

    /// `id=value;id=value` of the requested values, invariant format. With `changed_only`, only those that differ from
    /// their default.
    pub fn serialize(&self, changed_only: bool) -> String {
        self.items
            .iter()
            .filter(|setting| !changed_only || setting.requested() != setting.default)
            .map(|setting| format!("{}={}", setting.id, setting.requested()))
            .collect::<Vec<_>>()
            .join(";")
    }

    /// Reads [`serialize`](Self::serialize) output. Malformed entries come back in the errors, never as a failure.
    pub fn parse(text: &str) -> (BTreeMap<String, f32>, Vec<String>) {
        let mut values = BTreeMap::new();
        let mut errors = Vec::new();
        for entry in text.split(';').map(str::trim).filter(|e| !e.is_empty()) {
            let parsed = entry.split_once('=').and_then(|(id, value)| {
                let value = value.trim().parse::<f32>().ok()?;
                (!id.trim().is_empty() && value.is_finite()).then(|| (id.trim().to_owned(), value))
            });
            match parsed {
                Some((id, value)) => {
                    values.insert(id, value);
                }
                None => errors.push(format!("Malformed graphics setting '{entry}'.")),
            }
        }
        (values, errors)
    }

    /// Whether `id` counts as an explicit player choice (saved from disk or differing from default).
    pub fn is_chosen(&self, id: &str) -> bool {
        self.get(id)
            .is_some_and(|s| self.chosen_saved.contains(id) || s.requested() != s.default)
    }

    /// Marks `id` as a saved player choice so it stays persisted even when equal to the default.
    pub fn mark_chosen(&mut self, id: &str) {
        if self.get(id).is_some() && self.chosen_saved.insert(id.to_owned()) {
            self.bump();
        }
    }

    /// Clears the saved-choice marker for `id`. Values that still differ from default remain chosen.
    pub fn clear_chosen(&mut self, id: &str) {
        if self.chosen_saved.remove(id) {
            self.bump();
        }
    }

    /// Player-chosen values matching C# `GraphicsPreferences.Chosen`: saved IDs plus any setting
    /// whose requested value differs from its default.
    pub fn chosen_values(&self) -> BTreeMap<String, f32> {
        self.items
            .iter()
            .filter(|s| self.chosen_saved.contains(&s.id) || s.requested() != s.default)
            .map(|s| (s.id.clone(), s.requested()))
            .collect()
    }

    /// Serializes [`Self::chosen_values`] in the invariant `id=value;...` format.
    pub fn serialize_chosen(&self) -> String {
        self.chosen_values()
            .into_iter()
            .map(|(id, value)| format!("{id}={value}"))
            .collect::<Vec<_>>()
            .join(";")
    }

    /// Stages parsed values. Returns what could not be staged, with the reason.
    pub fn apply_values(&mut self, values: &BTreeMap<String, f32>) -> Vec<String> {
        let mut errors = Vec::new();
        for (id, &value) in values {
            if let Err(rejection) = self.stage(id, value) {
                errors.push(rejection.to_string());
            }
        }
        errors
    }

    /// Stages saved player choices and marks every successfully applied ID as chosen so
    /// default-equal saved choices survive future round-trips.
    pub fn apply_saved_values(&mut self, values: &BTreeMap<String, f32>) -> Vec<String> {
        let mut errors = Vec::new();
        for (id, &value) in values {
            match self.stage(id, value) {
                Ok(()) => self.mark_chosen(id),
                Err(rejection) => errors.push(rejection.to_string()),
            }
        }
        errors
    }
}
