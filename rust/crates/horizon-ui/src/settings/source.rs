//! Who holds the settings: the `SettingsSource` a page reads and changes, a section of the settings file
//! (`SettingsSections`, `FileSectionSource`), in memory (`MemorySource`) and where a preference file is
//! (`PreferenceFile`). Port of `ISettingsSource`, `SettingsSections`, `FileSectionSource` and `UIPreferenceFile`.
use super::model::{UiSetting, values_same};
use horizon_hidl::{DataError, Value, read_declarations, read_some_declarations};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

/// A section of a program's settings as a settings page shows it, with each key's description, current value and
/// what a change does. The program that owns a section applies a change at once, and the other program writes it to
/// the file for the owner to reload.
pub trait SettingsSource {
    /// Which section of the file it is (`SettingsSections::TERMINAL` and so on).
    fn section(&self) -> &str;
    /// Its settings, their keys as the section writes them.
    fn settings(&self) -> &[UiSetting];
    fn get(&self, key: &str) -> Option<Value>;
    /// Whether a setting differs from its default value.
    fn is_modified(&self, key: &str) -> bool;
    fn set(&mut self, key: &str, value: Value);
    /// Resets a setting to its default value.
    fn reset(&mut self, key: &str);
    /// A setting's default value, which its reset restores and names, `None` for a section that has none.
    fn default_value(&self, _key: &str) -> Option<Value> {
        None
    }
    /// One of a setting's buttons pressed (the picture's Choose), by which, nothing unless a section has buttons.
    fn press(&mut self, _key: &str, _which: usize) {}
    /// Reads what the source holds again, for after a file changed somewhere else. True when something changed.
    fn reload(&mut self) -> bool {
        false
    }
}

/// Reads and writes the text of a settings file, so the same code saves on disk, in a test or wherever a host keeps
/// its files. Both can fail, the writer must replace the file whole or not at all.
pub trait SettingsStorage {
    fn read(&self, path: &Path) -> io::Result<String>;
    fn write(&self, path: &Path, text: &str) -> io::Result<()>;
    fn exists(&self, path: &Path) -> bool;
}

/// The files of the machine, saved atomically (written beside it, then renamed over it) and through a link to the
/// file it points at, retrying the temporary sharing conflicts a program reading the file at the same moment causes.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskStorage;

const RETRIES: usize = 5;

/// Whether a file that is missing is being written at the moment. Whoever replaces a file has its new or its old
/// text beside it under a longer name (`settings.hor.123.tmp`, `settings.hor~`). Without one it just isn't there,
/// as most settings files aren't, and waiting for it would only hold up the window.
fn is_being_replaced(path: &Path) -> bool {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let name = name.as_encoded_bytes();
    std::fs::read_dir(folder).is_ok_and(|files| {
        files.flatten().any(|file| {
            let other = file.file_name();
            let other = other.as_encoded_bytes();
            other.len() > name.len() && other.starts_with(name)
        })
    })
}

fn retry<T>(
    mut action: impl FnMut() -> io::Result<T>,
    retry_missing: impl Fn() -> bool,
) -> io::Result<T> {
    let mut tried = 0;
    loop {
        match action() {
            Err(error)
                if tried < RETRIES
                    && (matches!(
                        error.kind(),
                        io::ErrorKind::PermissionDenied
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) || (error.kind() == io::ErrorKind::NotFound
                        && tried < 1
                        && retry_missing())) =>
            {
                tried += 1;
                // A browser can't sleep and has no files anyway, it fails the first time.
                #[cfg(not(target_arch = "wasm32"))]
                std::thread::sleep(std::time::Duration::from_millis(15 * tried as u64));
            }
            other => return other,
        }
    }
}

impl SettingsStorage for DiskStorage {
    fn read(&self, path: &Path) -> io::Result<String> {
        retry(|| std::fs::read_to_string(path), || is_being_replaced(path))
    }
    fn write(&self, path: &Path, text: &str) -> io::Result<()> {
        // A link is written through, the file it points at gets the new text and the link stays.
        let target = match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
            }
            _ => path.to_path_buf(),
        };
        if let Some(folder) = target.parent().filter(|f| !f.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)?;
        }
        let mut name = target
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        name.push(format!(".{}.tmp", std::process::id()));
        let temporary = target.with_file_name(name);
        retry(
            || {
                std::fs::write(&temporary, text)?;
                std::fs::rename(&temporary, &target).inspect_err(|_| {
                    let _ = std::fs::remove_file(&temporary);
                })
            },
            || false,
        )
    }
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
}

/// A UI save and its optional legacy file (`UIPreferenceFile`). A path with no extension is a `.hor` file and the
/// path itself is the legacy file it was before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreferenceFile {
    pub path: PathBuf,
    pub legacy_path: Option<PathBuf>,
}

impl PreferenceFile {
    pub fn for_path(path: impl AsRef<Path>, legacy_path: Option<PathBuf>) -> Self {
        let path = path.as_ref();
        if Self::has_extension(path) {
            Self {
                path: path.to_path_buf(),
                legacy_path,
            }
        } else {
            let mut named = path.as_os_str().to_os_string();
            named.push(".hor");
            Self {
                path: PathBuf::from(named),
                legacy_path: legacy_path.or_else(|| Some(path.to_path_buf())),
            }
        }
    }

    // Whether the last part of a path has an extension, `.hex` has (the way `Path.HasExtension` says), `file.` hasn't
    fn has_extension(path: &Path) -> bool {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.rfind('.').is_some_and(|at| at + 1 < name.len()))
    }

    /// The file that is there, the path or else the legacy one, `None` for neither.
    pub fn existing_path(&self, storage: &dyn SettingsStorage) -> Option<&Path> {
        if storage.exists(&self.path) {
            return Some(&self.path);
        }
        self.legacy_path
            .as_deref()
            .filter(|legacy| storage.exists(legacy))
    }

    /// Whether a file's text is HIDL: it is called `.hor` or starts with `let <name> =`.
    pub fn is_hidl(path: &Path, name: &str, text: &str) -> bool {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("hor"))
            || text.trim_start().starts_with(&format!("let {name} ="))
    }
}

/// A settings file that doesn't read: what's wrong with it and where, the line and the column from 1 (0 when it's the
/// whole file, one that declares no settings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsReadError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for SettingsReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "{} (line {}, column {})",
                self.message, self.line, self.column
            )
        } else {
            f.write_str(&self.message)
        }
    }
}
impl std::error::Error for SettingsReadError {}

/// Hex's settings file, `settings.hor`: a `settings` object with one section each for the terminal, the editor and
/// the extensions. Each program reads and writes only its own section. The file is read again just before a write so
/// the other sections keep their current values, and two programs running at once don't overwrite each other. A legacy
/// file with the terminal's keys at the top level is read as the terminal section and written in sections on the next
/// save.
pub struct SettingsSections;

pub type Properties = Vec<(String, Value)>;

/// What a write does with a file that is there and doesn't read as settings (a typo somebody made by hand, half a
/// file). One that is missing or blank is just written; one that can't be read at all is never written over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnMalformed {
    /// The write fails and says why, the file is left alone and the changes wait to be saved ([`FileSectionSource`])
    /// or are handed back. Nothing is lost whatever the file has in it.
    #[default]
    Refuse,
    /// The file's text is saved beside it (`settings.hor.bak`) and a new file is written. A program that would rather
    /// not leave the changes waiting for somebody to fix the file picks this.
    BackUp,
    /// A new file is written over it, what the C# page does. The sections it had are lost.
    Replace,
}

impl SettingsSections {
    pub const TERMINAL: &'static str = "terminal";
    pub const EDITOR: &'static str = "editor";
    pub const EXTENSIONS: &'static str = "extensions";
    const ORDER: [&'static str; 3] = [Self::TERMINAL, Self::EDITOR, Self::EXTENSIONS];

    /// What's said when a file declares no settings at all.
    pub const MISSING: &'static str = "it has to declare settings with an editor section, like let settings = { editor: { tab_size: 4 } };";

    /// The settings object a file declares, `None` for a file that isn't there or doesn't read.
    pub fn read(storage: &dyn SettingsStorage, path: &Path) -> Option<Properties> {
        Self::try_read(storage, path).ok().flatten()
    }

    /// The settings object a file declares, `Ok(None)` for a file that isn't there, and why when it doesn't read.
    pub fn try_read(
        storage: &dyn SettingsStorage,
        path: &Path,
    ) -> Result<Option<Properties>, SettingsReadError> {
        match storage.read(path) {
            Ok(text) => Self::read_text(&text).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(SettingsReadError {
                message: error.to_string(),
                line: 0,
                column: 0,
            }),
        }
    }

    /// What can be read of the settings object a file declares, and what is wrong with the file. Nothing and no mistake
    /// for a file that isn't there. A program starts with it, and doesn't write such a file, see [`OnMalformed`].
    pub fn try_read_some(storage: &dyn SettingsStorage, path: &Path) -> (Option<Properties>, Option<SettingsReadError>) {
        match storage.read(path) {
            Ok(text) => {
                let (settings, wrong) = Self::read_some_text(&text);
                (Some(settings), wrong)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (None, None),
            Err(error) => (None, Some(SettingsReadError { message: error.to_string(), line: 0, column: 0 })),
        }
    }

    /// [`Self::read_text`] for a file that may have a mistake: what can be read of it, and the first mistake. One entry
    /// that isn't right costs no other one.
    pub fn read_some_text(text: &str) -> (Properties, Option<SettingsReadError>) {
        let whole = match Self::read_text(text) {
            Ok(settings) => return (settings, None),
            Err(wrong) => wrong,
        };
        let (globals, _) = read_some_declarations("settings", text);
        let has_object = globals.iter().any(|(name, value)| name == "settings" && matches!(value, Value::Object(_)));
        if has_object || Self::is_sectioned(&globals) {
            let settings = globals.iter().find_map(|(name, value)| match value {
                Value::Object(settings) if name == "settings" => Some(settings.clone()),
                _ => None,
            });
            return (settings.unwrap_or(globals), Some(whole));
        }
        // Only the inside of the object, with its lines one further down
        let (globals, wrong) = read_some_declarations("settings", &format!("let settings = {{\n{text}\n}};"));
        match (globals.into_iter().next(), wrong) {
            (Some((_, Value::Object(settings))), Some(wrong)) if Self::is_sectioned(&settings) => {
                let line = wrong.line.saturating_sub(1).max(1);
                (settings, Some(SettingsReadError { message: wrong.message, line, column: wrong.column }))
            }
            _ => (Vec::new(), Some(whole)),
        }
    }

    // The file is data, and nothing in it runs
    fn declared(text: &str) -> Result<Properties, DataError> {
        read_declarations("settings", text)
    }

    /// The settings object of a file's text. A file without the `settings` object round it is read too, one that
    /// declares `let editor = { ... };` (or terminal, or extensions) at the top, or that is only the inside of the
    /// object. It's written back with the object round it.
    pub fn read_text(text: &str) -> Result<Properties, SettingsReadError> {
        let globals = match Self::declared(text) {
            Ok(globals) => globals,
            // What it says is about the file as it is, not the one with the object put round it
            Err(error) => {
                return Self::unwrapped(text).ok_or(SettingsReadError {
                    message: error.message,
                    line: error.line,
                    column: error.column,
                });
            }
        };
        if let Some((_, Value::Object(settings))) =
            globals.iter().find(|(name, _)| name == "settings")
        {
            return Ok(settings.clone());
        }
        // The sections declared at the top without the object round them
        let loose: Properties = Self::ORDER
            .iter()
            .filter_map(|name| {
                globals
                    .iter()
                    .find(|(declared, value)| declared == name && matches!(value, Value::Object(_)))
                    .cloned()
            })
            .collect();
        if !loose.is_empty() {
            return Ok(loose);
        }
        Self::unwrapped(text).ok_or(SettingsReadError {
            message: Self::MISSING.to_owned(),
            line: 0,
            column: 0,
        })
    }

    // The text read as the inside of the settings object, None when that doesn't read either or has none of the sections
    fn unwrapped(text: &str) -> Option<Properties> {
        let globals = Self::declared(&format!("let settings = {{\n{text}\n}};")).ok()?;
        match globals.into_iter().find(|(name, _)| name == "settings") {
            Some((_, Value::Object(settings))) if Self::is_sectioned(&settings) => Some(settings),
            _ => None,
        }
    }

    /// Whether a settings object is in sections, rather than the terminal's keys at the top as before.
    pub fn is_sectioned(settings: &[(String, Value)]) -> bool {
        settings.iter().any(|(name, value)| {
            Self::ORDER.contains(&name.as_str()) && matches!(value, Value::Object(_))
        })
    }

    /// A section of a settings object, the whole of an old one for the terminal's, empty when it isn't there.
    pub fn section(settings: &[(String, Value)], name: &str) -> Properties {
        match settings.iter().find(|(key, _)| key == name) {
            Some((_, Value::Object(section))) => section.clone(),
            _ if name == Self::TERMINAL && !Self::is_sectioned(settings) => settings.to_vec(),
            _ => Vec::new(),
        }
    }

    fn about(section: &str) -> Option<&'static str> {
        match section {
            Self::TERMINAL => Some("Terminal settings, for Dusk and Dawn's terminal page."),
            Self::EDITOR => Some("Editor settings, for Dawn."),
            Self::EXTENSIONS => Some("Extension settings, by extension id."),
            _ => None,
        }
    }

    // the sections an old or a sectioned file has, an old one's being the terminal's
    fn kept_names(kept: &[(String, Value)]) -> Vec<String> {
        if Self::is_sectioned(kept) {
            kept.iter()
                .filter(|(_, value)| matches!(value, Value::Object(_)))
                .map(|(name, _)| name.clone())
                .collect()
        } else if kept.is_empty() {
            Vec::new()
        } else {
            vec![Self::TERMINAL.to_owned()]
        }
    }

    /// The file's text with these sections written as given and the rest as `kept` has them (what the file at the
    /// path has now, none when there is no file). A section is its keys with the help comment written above each;
    /// `help` gives it for the sections that are kept as they were (the terminal registers its own).
    pub fn compose(
        kept: &[(String, Value)],
        sections: &[(&str, Vec<(String, Value, Option<String>)>)],
        help: &dyn Fn(&str, &str) -> Option<String>,
    ) -> String {
        let mut written: Vec<String> = Vec::new();
        let mut names: Vec<String> = Self::ORDER.iter().map(|s| (*s).to_owned()).collect();
        names.extend(Self::kept_names(kept));
        names.extend(sections.iter().map(|(name, _)| (*name).to_owned()));

        let mut out = String::new();
        out.push_str("// Hex's settings for the editor (Dawn) and the terminal (Dusk), one section each. Hex writes this file when a\n");
        out.push_str("// setting changes in the Settings window and reloads it when it is saved. You can edit it by hand. A missing key\n");
        out.push_str("// uses its default value.\n");
        out.push_str("#define dusk\n#define hex_settings\n");
        out.push_str("let settings = {\n");
        for name in names {
            if written.contains(&name) {
                continue;
            }
            written.push(name.clone());
            let given = sections.iter().find(|(given, _)| *given == name);
            let entries: Vec<(String, Value, Option<String>)> = match given {
                Some((_, entries)) => entries.clone(),
                None => {
                    let section = Self::section(kept, &name);
                    if section.is_empty() && !kept.iter().any(|(key, _)| *key == name) {
                        continue;
                    }
                    section
                        .into_iter()
                        .map(|(key, value)| {
                            let comment = help(&name, &key);
                            (key, value, comment)
                        })
                        .collect()
                }
            };
            if let Some(about) = Self::about(&name) {
                push_comment(&mut out, 1, about);
            }
            push_key(&mut out, 1, &name);
            if entries.is_empty() {
                out.push_str("{},\n");
                continue;
            }
            out.push_str("{\n");
            for (key, value, comment) in &entries {
                if let Some(comment) = comment.as_deref().filter(|c| !c.is_empty()) {
                    push_comment(&mut out, 2, comment);
                }
                push_key(&mut out, 2, key);
                out.push_str(&indented(&horizon_hidl::write_value(value), 2));
                out.push_str(",\n");
            }
            out.push_str("    },\n");
        }
        out.push_str("};\n");
        out
    }

    /// The file's text with these sections written as given and the rest as the file at `path` has them now.
    pub fn write(
        storage: &dyn SettingsStorage,
        path: Option<&Path>,
        sections: &[(&str, Vec<(String, Value, Option<String>)>)],
        help: &dyn Fn(&str, &str) -> Option<String>,
    ) -> String {
        Self::compose(&Self::read_kept(storage, path), sections, help)
    }

    /// What `write` says, but a file that is there and can't be used is an error, not a file to write over, so the
    /// sections it holds that can't be seen are never lost:
    ///
    /// - a file that is missing, or has nothing in it but blanks, is written new;
    /// - a file that can't be read at all (somebody else has it open, no rights to it, not UTF-8) is an error;
    /// - a file that is there but doesn't read as settings is an error too (`InvalidData`, the message says where),
    ///   with [`OnMalformed::Refuse`], what the C# page does differently (it writes a new file over it).
    pub fn try_write(
        storage: &dyn SettingsStorage,
        path: Option<&Path>,
        sections: &[(&str, Vec<(String, Value, Option<String>)>)],
        help: &dyn Fn(&str, &str) -> Option<String>,
    ) -> io::Result<String> {
        Self::try_write_with(storage, path, sections, help, OnMalformed::Refuse)
    }

    /// `try_write` with what to do with a file that is there and doesn't read.
    pub fn try_write_with(
        storage: &dyn SettingsStorage,
        path: Option<&Path>,
        sections: &[(&str, Vec<(String, Value, Option<String>)>)],
        help: &dyn Fn(&str, &str) -> Option<String>,
        on_malformed: OnMalformed,
    ) -> io::Result<String> {
        let kept = match path {
            None => Vec::new(),
            Some(path) => Self::try_kept(storage, path, on_malformed)?,
        };
        Ok(Self::compose(&kept, sections, help))
    }

    /// The sections a file has now, to be kept when it's written: none for a file that is missing or blank, an error
    /// for one that can't be read, and for one that doesn't read what `on_malformed` says (it is an error with
    /// `Refuse`, nothing to keep after the file's text was saved beside it with `BackUp`, and nothing to keep with
    /// `Replace`).
    pub fn try_kept(
        storage: &dyn SettingsStorage,
        path: &Path,
        on_malformed: OnMalformed,
    ) -> io::Result<Properties> {
        let text = match storage.read(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        match Self::read_text(&text) {
            Ok(kept) => Ok(kept),
            Err(error) => match on_malformed {
                OnMalformed::Refuse => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{error}; the file is left as it is"),
                )),
                OnMalformed::Replace => Ok(Vec::new()),
                OnMalformed::BackUp => {
                    storage.write(&Self::backup_path(path), &text)?;
                    Ok(Vec::new())
                }
            },
        }
    }

    /// Where a file that doesn't read is saved before it is written over, the file's name with `.bak` after it.
    pub fn backup_path(path: &Path) -> PathBuf {
        let mut name = path.as_os_str().to_os_string();
        name.push(".bak");
        PathBuf::from(name)
    }

    fn read_kept(storage: &dyn SettingsStorage, path: Option<&Path>) -> Properties {
        // A missing or malformed file can be recreated
        path.and_then(|path| Self::try_read(storage, path).ok().flatten())
            .unwrap_or_default()
    }
}

fn push_comment(out: &mut String, depth: usize, text: &str) {
    for line in text.lines() {
        out.push_str(&"    ".repeat(depth));
        out.push_str("// ");
        out.push_str(line);
        out.push('\n');
    }
}

fn push_key(out: &mut String, depth: usize, key: &str) {
    out.push_str(&"    ".repeat(depth));
    let plain = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        out.push_str(key);
    } else {
        out.push('"');
        out.push_str(&key.replace('\\', "\\\\").replace('"', "\\\""));
        out.push('"');
    }
    out.push_str(": ");
}

// Every line after the first of a written value carries the depth it sits at
fn indented(text: &str, depth: usize) -> String {
    text.replace('\n', &format!("\n{}", "    ".repeat(depth)))
}

fn lookup<'a>(values: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    values.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// A section of the settings file edited directly in the file, for a program that doesn't own it (Dusk showing the
/// editor settings). A change is written to the file at once with the other sections kept, and the program that owns
/// the section applies it when it starts or reloads the file.
pub struct FileSectionSource {
    path: Option<PathBuf>,
    section: String,
    settings: Vec<UiSetting>,
    usual: Vec<(String, Value)>,
    storage: Box<dyn SettingsStorage>,
    /// What the file's section said when it was read last, and the text that was.
    cached_text: Option<String>,
    cached_base: Option<Properties>,
    /// The section as the page shows it: the file's with `unsaved` on top.
    cached_values: Option<Properties>,
    /// The changes whose save failed, in the order they were made (`None` for a key reset). They're put on top of
    /// whatever the file has when the save is tried again, so what was changed in the file by hand meanwhile is
    /// kept, and are dropped only when the file has them.
    unsaved: Vec<(String, Option<Value>)>,
    on_malformed: OnMalformed,
    last_failure: Option<String>,
    /// What one of a setting's buttons does in the mode showing it, called with the key and which.
    pub pressed: Option<Box<dyn FnMut(&str, usize)>>,
    /// Called after a change was written, for the mode showing it to put what's its own in force.
    pub changed: Option<Box<dyn FnMut()>>,
    /// Reports a failed save while values are waiting to be kept, once for each different reason.
    pub save_failed: Option<Box<dyn FnMut(&str)>>,
    help: Box<dyn Fn(&str, &str) -> Option<String>>,
}

/// `base` with the unsaved changes put on top.
fn overlay(mut base: Properties, unsaved: &[(String, Option<Value>)]) -> Properties {
    for (key, value) in unsaved {
        match value {
            Some(value) => match base.iter_mut().find(|(k, _)| k == key) {
                Some(existing) => existing.1 = value.clone(),
                None => base.push((key.clone(), value.clone())),
            },
            None => base.retain(|(k, _)| k != key),
        }
    }
    base
}

impl FileSectionSource {
    pub fn new(
        path: Option<PathBuf>,
        section: impl Into<String>,
        settings: Vec<UiSetting>,
        usual: Vec<(String, Value)>,
    ) -> Self {
        Self::with_storage(path, section, settings, usual, Box::new(DiskStorage))
    }

    pub fn with_storage(
        path: Option<PathBuf>,
        section: impl Into<String>,
        settings: Vec<UiSetting>,
        usual: Vec<(String, Value)>,
        storage: Box<dyn SettingsStorage>,
    ) -> Self {
        let mut source = Self {
            path,
            section: section.into(),
            settings,
            usual,
            storage,
            cached_text: None,
            cached_base: None,
            cached_values: None,
            unsaved: Vec::new(),
            on_malformed: OnMalformed::Refuse,
            last_failure: None,
            pressed: None,
            changed: None,
            save_failed: None,
            help: Box::new(|_, _| None),
        };
        let _ = source.values();
        source
    }

    /// The help comment of a key in the sections it keeps as the file has them.
    pub fn help_with(mut self, help: impl Fn(&str, &str) -> Option<String> + 'static) -> Self {
        self.help = Box::new(help);
        self
    }

    /// What is done with a file that is there and doesn't read when a change is saved, [`OnMalformed::Refuse`] unless
    /// this says otherwise.
    pub fn on_malformed(mut self, policy: OnMalformed) -> Self {
        self.on_malformed = policy;
        self
    }

    /// Whether values are waiting for a save that failed.
    pub fn has_pending(&self) -> bool {
        !self.unsaved.is_empty()
    }

    /// The keys waiting for a save that failed.
    pub fn pending_keys(&self) -> Vec<&str> {
        self.unsaved.iter().map(|(key, _)| key.as_str()).collect()
    }

    /// Tries the save that failed again, with what the file has now under the waiting changes. True when nothing is
    /// waiting afterwards. A program calls it when the file was fixed or the disk is back; `reload` does it too.
    pub fn retry_save(&mut self) -> bool {
        if self.unsaved.is_empty() {
            return true;
        }
        self.flush()
    }

    /// What the file's section has now (the cached values when the file can't be read or doesn't read), with the
    /// waiting changes on top.
    fn values(&mut self) -> Properties {
        let Some(path) = self.path.clone() else {
            return Vec::new();
        };
        let base = match self.storage.read(&path) {
            Ok(text) => {
                if self.cached_text.as_deref() == Some(text.as_str())
                    && let Some(base) = &self.cached_base
                {
                    base.clone()
                } else if text.trim().is_empty() {
                    self.cached_text = Some(text);
                    self.cached_base = Some(Vec::new());
                    Vec::new()
                } else {
                    match SettingsSections::read_text(&text) {
                        Ok(settings) => {
                            let base = SettingsSections::section(&settings, &self.section);
                            self.cached_text = Some(text);
                            self.cached_base = Some(base.clone());
                            base
                        }
                        // A file that doesn't read keeps what was read before
                        Err(_) => self.cached_base.clone().unwrap_or_default(),
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.cached_text = None;
                self.cached_base = Some(Vec::new());
                Vec::new()
            }
            Err(_) => self.cached_base.clone().unwrap_or_default(),
        };
        let values = overlay(base, &self.unsaved);
        self.cached_values = Some(values.clone());
        values
    }

    /// The file written with the waiting changes on top of what it has now, its other sections kept. On a failure
    /// nothing was written and the changes stay waiting.
    fn try_flush(&self, path: &Path) -> io::Result<(String, Properties, Properties)> {
        let kept = SettingsSections::try_kept(self.storage.as_ref(), path, self.on_malformed)?;
        let base = SettingsSections::section(&kept, &self.section);
        let values = overlay(base.clone(), &self.unsaved);
        let entries: Vec<(String, Value, Option<String>)> = values
            .iter()
            .map(|(key, value)| {
                let help = self
                    .settings
                    .iter()
                    .find(|setting| setting.key == *key)
                    .map(|setting| setting.help.clone());
                (key.clone(), value.clone(), help)
            })
            .collect();
        let composed = SettingsSections::compose(
            &kept,
            &[(self.section.as_str(), entries)],
            self.help.as_ref(),
        );
        self.storage.write(path, &composed)?;
        Ok((composed, base, values))
    }

    /// Writes the waiting changes. True when they're in the file.
    fn flush(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            return false;
        };
        match self.try_flush(&path) {
            Ok((composed, _, values)) => {
                self.cached_text = Some(composed);
                self.cached_base = Some(values.clone());
                self.cached_values = Some(values);
                self.unsaved.clear();
                self.last_failure = None;
                true
            }
            Err(error) => {
                let template = super::said::localized(
                    "@settings.save_failed",
                    "couldn't keep the settings for next time: {error}",
                );
                let notice = if template.contains("{error}") {
                    template.replace("{error}", &error.to_string())
                } else {
                    format!("{template}: {error}")
                };
                // The page shows what was asked for, the file has what it had
                self.cached_values = Some(overlay(
                    self.cached_base.clone().unwrap_or_default(),
                    &self.unsaved,
                ));
                if self.last_failure.as_deref() != Some(notice.as_str()) {
                    if let Some(report) = self.save_failed.as_mut() {
                        report(&notice);
                    }
                    self.last_failure = Some(notice);
                }
                false
            }
        }
    }

    fn write(&mut self, key: &str, value: Option<Value>) {
        if self.path.is_none() {
            return;
        }
        match self.unsaved.iter_mut().find(|(k, _)| k == key) {
            Some(existing) => existing.1 = value,
            None => self.unsaved.push((key.to_owned(), value)),
        }
        if self.flush()
            && let Some(changed) = self.changed.as_mut()
        {
            changed();
        }
    }
}

impl SettingsSource for FileSectionSource {
    fn section(&self) -> &str {
        &self.section
    }
    fn settings(&self) -> &[UiSetting] {
        &self.settings
    }
    fn get(&self, key: &str) -> Option<Value> {
        // The page asks through a shared reference: what was read last (`reload`, every write) answers.
        self.cached_values
            .as_ref()
            .and_then(|values| lookup(values, key))
            .or_else(|| lookup(&self.usual, key))
            .cloned()
    }
    fn is_modified(&self, key: &str) -> bool {
        self.cached_values
            .as_ref()
            .and_then(|values| lookup(values, key))
            .is_some_and(|value| !values_same(Some(value), lookup(&self.usual, key)))
    }
    fn set(&mut self, key: &str, value: Value) {
        self.write(key, Some(value));
    }
    fn reset(&mut self, key: &str) {
        self.write(key, None);
    }
    fn default_value(&self, key: &str) -> Option<Value> {
        lookup(&self.usual, key).cloned()
    }
    fn press(&mut self, key: &str, which: usize) {
        if let Some(pressed) = self.pressed.as_mut() {
            pressed(key, which);
        }
    }
    fn reload(&mut self) -> bool {
        let before = self.cached_values.clone();
        let _ = self.values();
        // A save that failed is tried again now the file has changed, the changes on top of what it says now
        if !self.unsaved.is_empty() {
            self.flush();
        }
        before != self.cached_values
    }
}

/// A source held in memory with the defaults it comes with, for a program that applies each change itself and keeps
/// the file its own way, and for a page of values that aren't a file's.
pub struct MemorySource {
    section: String,
    settings: Vec<UiSetting>,
    defaults: Vec<(String, Value)>,
    values: HashMap<String, Value>,
    /// Told after every change and reset with the key and the new value (`None` after a reset).
    pub on_change: Option<Box<dyn FnMut(&str, Option<&Value>)>>,
    /// Told when one of a setting's buttons is pressed.
    pub on_press: Option<Box<dyn FnMut(&str, usize)>>,
}

impl MemorySource {
    pub fn new(
        section: impl Into<String>,
        settings: Vec<UiSetting>,
        defaults: Vec<(String, Value)>,
    ) -> Self {
        Self {
            section: section.into(),
            settings,
            defaults,
            values: HashMap::new(),
            on_change: None,
            on_press: None,
        }
    }

    /// Every value that isn't its default, by key.
    pub fn changed_values(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.values.iter()
    }
}

impl SettingsSource for MemorySource {
    fn section(&self) -> &str {
        &self.section
    }
    fn settings(&self) -> &[UiSetting] {
        &self.settings
    }
    fn get(&self, key: &str) -> Option<Value> {
        self.values
            .get(key)
            .or_else(|| lookup(&self.defaults, key))
            .cloned()
    }
    fn is_modified(&self, key: &str) -> bool {
        self.values
            .get(key)
            .is_some_and(|value| !values_same(Some(value), lookup(&self.defaults, key)))
    }
    fn set(&mut self, key: &str, value: Value) {
        if values_same(Some(&value), lookup(&self.defaults, key)) {
            self.values.remove(key);
        } else {
            self.values.insert(key.to_owned(), value.clone());
        }
        if let Some(changed) = self.on_change.as_mut() {
            changed(key, Some(&value));
        }
    }
    fn reset(&mut self, key: &str) {
        self.values.remove(key);
        if let Some(changed) = self.on_change.as_mut() {
            changed(key, None);
        }
    }
    fn default_value(&self, key: &str) -> Option<Value> {
        lookup(&self.defaults, key).cloned()
    }
    fn press(&mut self, key: &str, which: usize) {
        if let Some(pressed) = self.on_press.as_mut() {
            pressed(key, which);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod disk_tests {
    use super::*;

    #[test]
    fn only_a_missing_file_that_is_being_written_is_waited_for() {
        let folder = std::env::temp_dir().join(format!("horizon-missing-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.hor");
        assert!(!is_being_replaced(&file));
        let without_folder = folder.join("none").join("settings.hor");
        assert!(!is_being_replaced(&without_folder));
        std::fs::write(folder.join("settings.ho"), "").unwrap();
        std::fs::write(folder.join("keys.hor.1.tmp"), "").unwrap();
        assert!(!is_being_replaced(&file));

        let missing = DiskStorage.read(&file).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);

        std::fs::write(folder.join("settings.hor.1.tmp"), "").unwrap();
        assert!(is_being_replaced(&file));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
