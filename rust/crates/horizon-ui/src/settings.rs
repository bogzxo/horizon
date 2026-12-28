//! Settings: what a program lets people change, kept in files, checked when it's changed and shown as a page with a
//! search, the sections down the left and a row for each setting. Port of the settings of Horizon.UI
//! (`SettingsPage`, `SettingRow`, `SettingsWindow`, `SettingsTexts`, `ISettingsSource`, `FileSectionSource`,
//! `UIPreferenceFile` and `UISetting`).
//!
//! - `UiSetting` describes one setting and checks the values it can be (`model`).
//! - A `SettingsSource` holds the values of some settings: `FileSectionSource` over a section of a settings file
//!   (`SettingsSections`, `PreferenceFile`), `MemorySource` over nothing but the program.
//! - `SettingsPage` is the widget: add sources, put it in a `Ui`, read its `SettingsEvent`s with `take_events`.
//! - `SettingsWindow` sizes the page for the screen it opens on.
mod access;
mod around;
mod carry;
pub mod draw;
pub mod edit;
pub mod help;
pub mod input;
pub mod menus;
pub mod model;
pub mod page;
pub mod panels;
mod said;
pub mod search;
pub mod source;
pub mod state;
pub mod terminal_features;
pub mod window;

pub use around::PageButton;
pub use carry::{SettingChange, TakenAlong};
pub use edit::LineEdit;
pub use help::KeyHelp;
pub use menus::{SettingsMenu, first_sentence};
pub use model::{
    in_words,
    RESET_TO_DEFAULT, SettingKind, SettingsTexts, UiSetting, capitalised, in_part, list_items,
    list_line, list_value, pairs_line, pairs_of, pairs_value, parse_list_line, parse_pairs_line,
    part_of, said, trim_number, values_same,
};
pub use page::{MetricOverrides, SettingsEvent, SettingsMetrics, SettingsPage, StatusAction};
pub use panels::{Panel, PanelFocus};
pub use source::{
    DiskStorage, FileSectionSource, MemorySource, OnMalformed, PreferenceFile, SettingsReadError,
    SettingsSections, SettingsSource, SettingsStorage,
};
pub use state::SettingsState;
pub use terminal_features::{FeatureKeys, TerminalFeatureSettings};
pub use window::SettingsWindow;
