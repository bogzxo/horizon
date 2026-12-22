//! Fixtures of `reference_settings.rs`: the pages, sources and storages the C# settings tests build
//! (`SettingsPageTests`, `SettingsNavTests`, `SettingsWindowTests`, `SettingsSectionsTests`, `StorageTests`),
//! with real, safe backings: a source over a shared in-memory table, a storage over a shared in-memory table of
//! files, and a folder of the platform's temporary files that is the test's own and is emptied when it is dropped.
//! Nothing here reads or writes the settings of the person who runs the tests.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_hidl::Value;
use horizon_input::{Event, InputEvent, Key, Modifiers};
use horizon_ui::settings::{SettingKind, SettingsPage, SettingsSource, SettingsStorage, UiSetting};
use horizon_ui::{EventCtx, Widget};

/// `SettingsPageTests.Row`: a text setting with its group and help.
pub fn row(key: &str, group: &str, help: &str) -> UiSetting {
    UiSetting::new(key, key, SettingKind::Text, help).group(group)
}

/// A text of a string value.
pub fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

/// What a source holds and was asked, shared between the source the page owns and the test that reads it, as the
/// C# tests share a `Dictionary<string, IRuntimeValue>` with the page's delegates.
#[derive(Default)]
pub struct SourceState {
    pub values: HashMap<String, Value>,
    pub defaults: HashMap<String, Value>,
    /// How many times the page asked whether a setting is modified.
    pub modified_asked: usize,
}

/// A handle on what a `RecordingSource` holds.
pub type Handle = Rc<RefCell<SourceState>>;

/// How a source says a setting is modified.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Modified {
    /// `IsModified = values.ContainsKey`: a setting with a value is modified.
    WhenHeld,
    /// `IsModified = key => false`
    Never,
}

/// The `ISettingsSource` of the C# tests (`SettingsWindowTests.Source`) and the delegates of the page of
/// `SettingsPageTests` (`ValueOf`, `IsModified`, `OnChanged`, `OnReset`, `DefaultOf`) in one: values in a table.
pub struct RecordingSource {
    section: String,
    settings: Vec<UiSetting>,
    state: Handle,
    modified: Modified,
}

impl RecordingSource {
    pub fn new(section: &str, settings: Vec<UiSetting>, modified: Modified) -> (Self, Handle) {
        let state = Handle::default();
        (
            Self {
                section: section.to_owned(),
                settings,
                state: state.clone(),
                modified,
            },
            state,
        )
    }
}

impl SettingsSource for RecordingSource {
    fn section(&self) -> &str {
        &self.section
    }
    fn settings(&self) -> &[UiSetting] {
        &self.settings
    }
    fn get(&self, key: &str) -> Option<Value> {
        self.state.borrow().values.get(key).cloned()
    }
    fn is_modified(&self, key: &str) -> bool {
        let mut state = self.state.borrow_mut();
        state.modified_asked += 1;
        match self.modified {
            Modified::WhenHeld => state.values.contains_key(key),
            Modified::Never => false,
        }
    }
    fn set(&mut self, key: &str, value: Value) {
        self.state.borrow_mut().values.insert(key.to_owned(), value);
    }
    fn reset(&mut self, key: &str) {
        self.state.borrow_mut().values.remove(key);
    }
    fn default_value(&self, key: &str) -> Option<Value> {
        self.state.borrow().defaults.get(key).cloned()
    }
}

/// `SettingsPageTests.Made`: a page over five text settings in three sections, the ones named changed to "changed",
/// built the way its first update builds it.
pub fn made(changed: &[&str]) -> (SettingsPage, Handle) {
    let (source, state) = RecordingSource::new(
        "editor",
        vec![
            row("wrap_code", "Editor · Text", "Wraps long lines"),
            row(
                "wrap_flow",
                "Editor · Text",
                "How quickly wrapped words glide",
            ),
            row("tab_size", "Editor · Text", "How wide a tab is"),
            row("scrollback", "Terminal · Text", "How many lines are kept"),
            row("theme", "Look · Theme", "The colours"),
        ],
        Modified::WhenHeld,
    );
    for key in changed {
        state
            .borrow_mut()
            .values
            .insert((*key).to_owned(), text("changed"));
    }
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));
    (page, state)
}

/// `SettingsNavTests.Made`: a page over two parts of two sections each, the changed ones by their keys.
pub fn made_nav(first: &str, second: &str, changed: &[&str]) -> (SettingsPage, Handle) {
    let (source, state) = RecordingSource::new(
        "editor",
        vec![
            row("wrap_code", &format!("{first} · Text"), "Wraps long lines"),
            row("tab_size", &format!("{first} · Text"), "How wide a tab is"),
            row("zoom", &format!("{first} · Code"), "How big the code is"),
            row(
                "scrollback",
                &format!("{second} · Scrollback"),
                "How many lines are kept",
            ),
            row("bell", &format!("{second} · Input"), "What the bell does"),
        ],
        Modified::WhenHeld,
    );
    for key in changed {
        state
            .borrow_mut()
            .values
            .insert((*key).to_owned(), text("changed"));
    }
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));
    (page, state)
}

/// `SettingsPageTests.Linked`: a page over settings with keywords, a switch and what hangs off it, the way an
/// editor's catalog has them. Their values are held, none is ever modified, and `defaults` are what a reset puts back.
pub fn linked(defaults: Option<Vec<(&str, Value)>>) -> (SettingsPage, Handle) {
    let settings = vec![
        UiSetting::new(
            "wrap_code",
            "Wrap code",
            SettingKind::Flag,
            "Whether long lines wrap",
        )
        .group("Editor · Code")
        .keywords("word wrap wordwrap line wrap"),
        UiSetting::new(
            "code_zoom",
            "Code zoom",
            SettingKind::Number,
            "How big the code is",
        )
        .group("Editor · Code")
        .range(0.5, 3.0)
        .step(0.05)
        .slider()
        .unit("×")
        .keywords("font size zoom"),
        UiSetting::new(
            "tab_size",
            "Tab size",
            SettingKind::Whole,
            "How wide a tab is",
        )
        .group("Editor · Text")
        .range(1.0, 16.0)
        .keywords("tab width indent size"),
        UiSetting::new(
            "auto_save",
            "Save by itself",
            SettingKind::Flag,
            "Whether a file saves itself",
        )
        .group("Editor · Files"),
        UiSetting::new(
            "auto_save_delay",
            "Auto save delay",
            SettingKind::Number,
            "How long typing has stopped for",
        )
        .group("Editor · Files")
        .range(0.5, 10.0)
        .step(0.5)
        .slider()
        .unit("s")
        .depends_on("auto_save"),
        UiSetting::new("pull", "Pull with", SettingKind::Choice, "What a pull does")
            .group("Editor · Git")
            .choices(["merge", "ff_only"])
            .choice_labels(["Merge", "Fast-forward only"]),
        UiSetting::new(
            "picture",
            "Picture",
            SettingKind::Text,
            "The picture's file",
        )
        .group("Look · Backdrop"),
    ];
    let (source, state) = RecordingSource::new("editor", settings, Modified::Never);
    {
        let mut held = state.borrow_mut();
        held.values
            .insert("auto_save".to_owned(), Value::Bool(false));
        held.values
            .insert("auto_save_delay".to_owned(), Value::Number(1.0));
        held.values
            .insert("tab_size".to_owned(), Value::Number(4.0));
        for (key, value) in defaults.into_iter().flatten() {
            held.defaults.insert(key.to_owned(), value);
        }
    }
    let mut page = SettingsPage::new();
    page.add_source(Box::new(source));
    (page, state)
}

/// What the keys of a page are, in the order they show.
pub fn shown(page: &SettingsPage) -> Vec<String> {
    page.keys_shown()
}

/// `SettingsPage.RowsShown`
pub fn rows_shown(page: &SettingsPage) -> usize {
    page.keys_shown().len()
}

/// `SettingsPage.IsRowShown`
pub fn is_row_shown(page: &SettingsPage, key: &str) -> bool {
    page.keys_shown().iter().any(|shown| shown == key)
}

/// The keys held in a source, sorted.
pub fn held_keys(state: &Handle) -> Vec<String> {
    let mut keys: Vec<String> = state.borrow().values.keys().cloned().collect();
    keys.sort();
    keys
}

/// Strings of a list of literals.
pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// A key pressed and given to a page that has the keyboard, the way the runtime gives it: `Widget::event`.
pub fn press_key(page: &mut SettingsPage, key: Key) {
    let bounds = Rect::new(0.0, 0.0, 1040.0, 700.0);
    let mut ctx = EventCtx::new(bounds, bounds, true, true, false, true, Font::ui());
    page.event(
        &mut ctx,
        &Event {
            time: 0.0,
            event: InputEvent::Key {
                key,
                down: true,
                repeat: false,
            },
            modifiers: Modifiers::default(),
            mouse: Vec2::ZERO,
        },
    );
}

/// What a storage of files in memory holds and how many writes it took, so that a test can read what a source wrote
/// and count the saves (`StorageTests.MemoryStorage.Commits`).
#[derive(Default)]
pub struct Files {
    pub texts: BTreeMap<PathBuf, String>,
    pub commits: usize,
}

/// A settings storage over files held in memory. A clone is another handle on the same files.
#[derive(Clone, Default)]
pub struct MemoryStorage {
    pub files: Rc<RefCell<Files>>,
    reads: Rc<Cell<usize>>,
}

impl MemoryStorage {
    pub fn with(path: &Path, text: &str) -> Self {
        let storage = Self::default();
        storage
            .files
            .borrow_mut()
            .texts
            .insert(path.to_path_buf(), text.to_owned());
        storage
    }
    pub fn text_of(&self, path: &Path) -> Option<String> {
        self.files.borrow().texts.get(path).cloned()
    }
    pub fn commits(&self) -> usize {
        self.files.borrow().commits
    }
    pub fn reads(&self) -> usize {
        self.reads.get()
    }
}

impl SettingsStorage for MemoryStorage {
    fn read(&self, path: &Path) -> io::Result<String> {
        self.reads.set(self.reads.get() + 1);
        self.files
            .borrow()
            .texts
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))
    }
    fn write(&self, path: &Path, text: &str) -> io::Result<()> {
        let mut files = self.files.borrow_mut();
        files.texts.insert(path.to_path_buf(), text.to_owned());
        files.commits += 1;
        Ok(())
    }
    fn exists(&self, path: &Path) -> bool {
        self.files.borrow().texts.contains_key(path)
    }
}

static FOLDERS: AtomicU32 = AtomicU32::new(0);

/// A folder of the platform's temporary files that only the test uses (`Path.GetTempPath()` and a unique name, as the
/// C# tests make), the files in it removed one by one when it goes out of scope.
pub struct TempFolder {
    path: PathBuf,
}

impl TempFolder {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "horizon-reference-{name}-{}-{}",
            std::process::id(),
            FOLDERS.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("a folder of the test's own in the temporary files");
        Self { path }
    }
    pub fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(&self.path) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(&self.path);
    }
}
