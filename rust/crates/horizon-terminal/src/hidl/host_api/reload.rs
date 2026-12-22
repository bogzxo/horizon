//! What the host does when the files it was started from change: the settings read again, the keys bound again, a plugin
//! that was saved started again, one that is new found and one that is gone let go of.
//!
//! The host watches nothing itself. The application owns the file watcher (or whatever tells it a file changed, which
//! is also what a browser build has to do) and tells the host which path changed with
//! [`note_changed`](TerminalHostCore::note_changed). A path the host does not read is refused there, so unrelated writes
//! in the folder (a history file, a session file, a cache) queue nothing. An editor saving writes a file two or three
//! times, so what was noted is taken in only once the burst has been quiet for [`TerminalHostOptions::settle_seconds`]
//! of the time the application passes to [`reload_due`](TerminalHostCore::reload_due) from its own loop. With nothing
//! noted that call does nothing at all, and [`wake_in`](TerminalHostCore::wake_in) says nothing is to be waited for, so
//! an idle application is not woken to look.
//!
//! A plugin is replaced as a whole or not at all as far as that can be known before the old one is let go: the new file
//! is read and checked to be a program first, and if it is not, or cannot be read, the old plugin keeps running and the
//! user is told. One that reads and then fails as it runs is switched off with its commands taken away, as in C#.

use std::path::{Component, Path, PathBuf};

use super::bridge::{say, say_error};
use super::core::TerminalHostCore;
use super::panel::TerminalPanel;
use crate::hidl::plugin::FILE;

/// How long after the last of a burst of changes they are taken in, in seconds, when the options do not say.
pub const SETTLE_SECONDS: f32 = 0.2;

/// The paths that changed and have not been taken in, and how long it has been quiet since the last.
#[derive(Default)]
pub(super) struct Changes {
    paths: Vec<PathBuf>,
    quiet: f32,
}

/// What became of a plugin a change was taken in for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginChange {
    /// A new plugin, started because the application asked for new ones to be.
    Started,
    /// A new plugin, listed and switched off until the user switches it on.
    Found,
    /// One that was saved, run again from its file.
    Restarted,
    /// One that was saved and went wrong as it ran: it is switched off.
    Failed(String),
    /// One that was saved and could not be taken in (the file would not read, or is not a program), so the one running
    /// stays as it was. Why.
    Kept(String),
    /// One whose file is gone.
    Removed,
    /// One the settings now say is on (`true`) or off (`false`).
    Switched(bool),
}

/// What taking in a burst of changes did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// The settings were read again and something in them is different.
    pub settings: bool,
    /// The keys files were read again.
    pub keys: bool,
    /// The plugins it touched, by the name of their folder, in the order they were.
    pub plugins: Vec<(String, PluginChange)>,
}

impl Taken {
    /// Whether anything was done.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.settings && !self.keys && self.plugins.is_empty()
    }
}

/// A path as its parts without the dots, comparable without asking the disk (a file that was deleted is not there to
/// ask about). Lowercased on a system whose files are, which is not known here, so it is on Windows and macOS.
fn parts(path: &Path) -> Vec<String> {
    let fold = cfg!(any(target_os = "windows", target_os = "macos"));
    let mut out: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.last().is_some_and(|last| last != "..") {
                    out.pop();
                } else {
                    out.push("..".to_owned());
                }
            }
            other => {
                let text = other.as_os_str().to_string_lossy().replace('\\', "/");
                for piece in text.split('/').filter(|p| !p.is_empty()) {
                    out.push(if fold { piece.to_lowercase() } else { piece.to_owned() });
                }
                if text == "/" {
                    out.push("/".to_owned());
                }
            }
        }
    }
    out
}

/// Whether two paths are the same file.
fn same(a: &Path, b: &Path) -> bool {
    parts(a) == parts(b)
}

/// The folder of the plugin a path is in, under a plugin folder that is not built in. `None` for a path in none.
fn plugin_folder_of(path: &Path, roots: &[(PathBuf, bool)]) -> Option<PathBuf> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let wanted = parts(path);
    for (root, built_in) in roots {
        if *built_in {
            continue;
        }
        let base = parts(root);
        if wanted.len() > base.len() && wanted[..base.len()] == base[..] {
            // The folder is named as it was configured, with the first part inside it as the file system spells it
            let name = path
                .components()
                .filter(|c| !matches!(c, Component::CurDir))
                .nth(root.components().filter(|c| !matches!(c, Component::CurDir)).count())?;
            return Some(root.join(name.as_os_str()));
        }
    }
    None
}

impl TerminalHostCore {
    /// Whether a path is one the host reads: the settings file, a keys file, or anything inside the folder of one of the
    /// user's plugins. Not the plugins that come with the program, and not the other files that live beside them.
    #[must_use]
    pub fn is_watched(&self, path: &Path) -> bool {
        if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
            return false;
        }
        let options = &self.state.options;
        if options.settings_file.as_deref().is_some_and(|file| same(path, file)) {
            return true;
        }
        if options.keys_files.iter().any(|file| same(path, file)) {
            return true;
        }
        plugin_folder_of(path, &options.plugin_folders).is_some()
    }

    /// Tells the host a file changed. True when it is one the host reads and was queued, false and nothing done when it
    /// is not. The same path noted again in a burst is queued once, and the wait starts over.
    pub fn note_changed(&mut self, path: impl AsRef<Path>) -> bool {
        let path = path.as_ref();
        if !self.is_watched(path) {
            return false;
        }
        let changes = &mut self.state.changes;
        if !changes.paths.iter().any(|queued| same(queued, path)) {
            changes.paths.push(path.to_path_buf());
        }
        changes.quiet = 0.0;
        true
    }

    /// How many paths are waiting to be taken in.
    #[must_use]
    pub fn changes_pending(&self) -> usize {
        self.state.changes.paths.len()
    }

    /// How long until what was noted is to be taken in, in seconds, `None` when nothing was noted. What an application
    /// that sleeps until something happens asks for its next wake with.
    #[must_use]
    pub fn wake_in(&self) -> Option<f32> {
        if self.state.changes.paths.is_empty() {
            return None;
        }
        let settle = self.state.options.settle_seconds.max(0.0);
        Some((settle - self.state.changes.quiet).max(0.01))
    }

    /// Takes in what was noted once its burst has been quiet long enough, `seconds` being the time since the last call.
    /// `None` when nothing is waiting or the burst is not over; then nothing was read. This is the one place a change
    /// reaches the host, called from the application's own update so that it is never in the middle of a call a plugin
    /// is making.
    pub fn reload_due(
        &mut self,
        seconds: f32,
        panel: &mut dyn TerminalPanel,
    ) -> Option<Taken> {
        if self.state.changes.paths.is_empty() {
            return None;
        }
        if seconds.is_finite() && seconds > 0.0 {
            self.state.changes.quiet += seconds;
        }
        if self.state.changes.quiet < self.state.options.settle_seconds.max(0.0) {
            return None;
        }
        let paths = std::mem::take(&mut self.state.changes.paths);
        self.state.changes.quiet = 0.0;
        let options = &self.state.options;
        let (mut settings, mut keys) = (false, false);
        let mut folders: Vec<PathBuf> = Vec::new();
        for path in &paths {
            if options.settings_file.as_deref().is_some_and(|file| same(path, file)) {
                settings = true;
            } else if options.keys_files.iter().any(|file| same(path, file)) {
                keys = true;
            } else if let Some(folder) = plugin_folder_of(path, &options.plugin_folders) {
                if !folders.iter().any(|known| same(known, &folder)) {
                    folders.push(folder);
                }
            }
        }
        Some(self.take_in(settings, keys, &folders, panel))
    }

    /// Reads the keys files again and puts every command on what they say. A file that is not there is skipped; a file
    /// that does not read, or a key that is not one, is said to the user and the command keeps the key it had. Later
    /// files go over earlier ones, and a keys file wins over the key a command asks for whenever it is registered.
    pub fn load_keys(&mut self, panel: &mut dyn TerminalPanel) {
        if self.state.options.keys_files.is_empty() {
            return;
        }
        let files = self.state.options.keys_files.clone();
        self.state.commands.load_keys(&files);
        for problem in self.state.commands.take_problems() {
            say_error(&mut self.state, panel, &problem);
        }
    }

    /// What changed taken in: the settings read again, the keys bound again, the plugins in the given folders started
    /// again, found or let go of. [`reload_due`](Self::reload_due) works out what to ask for; an application that
    /// knows it can ask directly.
    pub fn take_in(
        &mut self,
        settings: bool,
        keys: bool,
        folders: &[PathBuf],
        panel: &mut dyn TerminalPanel,
    ) -> Taken {
        let mut taken = Taken::default();
        if settings {
            self.take_settings(panel, &mut taken);
        }
        if keys {
            self.load_keys(panel);
            say(&mut self.state, panel, "keys.hor read again");
            taken.keys = true;
        }
        for folder in folders {
            self.take_plugin(folder, panel, &mut taken);
        }
        taken
    }

    fn take_settings(&mut self, panel: &mut dyn TerminalPanel, taken: &mut Taken) {
        let before = self.disabled_plugins();
        match self.state.settings.reload() {
            Ok(false) => {}
            Ok(true) => {
                self.state.settings.apply();
                say(&mut self.state, panel, "settings.hor read again");
                taken.settings = true;
                self.follow_disabled(&before, panel, taken);
            }
            Err(why) => {
                let text = format!("settings.hor doesn't read, it is left as it was: {why}");
                say_error(&mut self.state, panel, &text);
            }
        }
    }

    /// The plugins whose place on the list of the switched off changed with the settings put on or off to match. One
    /// that went wrong and is off for that is not on the list and is left alone.
    fn follow_disabled(
        &mut self,
        before: &[String],
        panel: &mut dyn TerminalPanel,
        taken: &mut Taken,
    ) {
        let now = self.disabled_plugins();
        let has = |list: &[String], id: &str| list.iter().any(|n| n.eq_ignore_ascii_case(id));
        let ids: Vec<String> = self
            .plugins
            .iter()
            .filter(|p| !p.built_in())
            .map(|p| p.id())
            .collect();
        for id in ids {
            let (was, is) = (has(before, &id), has(&now, &id));
            if was == is {
                continue;
            }
            let Some(at) = self.position(&id) else { continue };
            if is {
                if self.plugins[at].enabled() {
                    self.switch_off(at);
                    taken.plugins.push((id, PluginChange::Switched(false)));
                }
            } else {
                let (folder, built_in) = (self.plugins[at].folder().to_path_buf(), false);
                self.load_with(folder, built_in, None, panel);
                taken.plugins.push((id, PluginChange::Switched(true)));
            }
        }
    }

    fn take_plugin(&mut self, folder: &Path, panel: &mut dyn TerminalPanel, taken: &mut Taken) {
        let Some(id) = folder.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return;
        };
        let present = folder.join(FILE).is_file();
        let known = self.plugins.iter().position(|p| same(p.folder(), folder));
        let change = match (known, present) {
            (None, false) => return,
            (None, true) => self.take_new(&id, folder, panel),
            (Some(at), false) => self.take_gone(at, panel),
            (Some(at), true) => {
                if !self.plugins[at].enabled() {
                    // Switched off by the user, what was saved is for when it is switched on
                    return;
                }
                self.restart(at, folder, panel)
            }
        };
        taken.plugins.push((id, change));
    }

    fn take_new(&mut self, id: &str, folder: &Path, panel: &mut dyn TerminalPanel) -> PluginChange {
        let start = self.state.options.start_new_plugins && !self.is_disabled(id);
        if start {
            let ran = self.load_with(folder.to_path_buf(), false, None, panel);
            let name = self.plugin_name(id);
            if ran {
                say(&mut self.state, panel, &format!("the plugin {name} started"));
                return PluginChange::Started;
            }
            return PluginChange::Failed(self.plugin_failure(id));
        }
        // Known and listed, off: the user decides. Putting it among the switched off is what makes it stay so
        let mut plugin = crate::hidl::plugin::TerminalPlugin::new(folder, false);
        plugin.set_enabled(false);
        let name = plugin.name().to_owned();
        self.state.folders.retain(|(p, _)| p != id);
        self.state.folders.push((id.to_owned(), folder.to_path_buf()));
        self.plugins.push(plugin);
        self.row(id, &name, false);
        let text = format!("the plugin {name} is new and is off until it is switched on");
        say(&mut self.state, panel, &text);
        PluginChange::Found
    }

    fn take_gone(&mut self, at: usize, panel: &mut dyn TerminalPanel) -> PluginChange {
        let id = self.plugins[at].id();
        let name = self.plugins[at].name().to_owned();
        self.state.forget(&id);
        self.plugins.remove(at);
        self.state.plugin_list.retain(|row| row.id != id);
        self.state.folders.retain(|(p, _)| *p != id);
        say(&mut self.state, panel, &format!("the plugin {name} is gone"));
        PluginChange::Removed
    }

    /// A plugin run again from its file if the file can be taken in, and left running as it was if it cannot.
    fn restart(&mut self, at: usize, folder: &Path, panel: &mut dyn TerminalPanel) -> PluginChange {
        let id = self.plugins[at].id();
        let name = self.plugins[at].name().to_owned();
        let kept = |why: String| format!("the plugin {name} changed and doesn't load, it goes on as it was: {why}");
        let source = match std::fs::read_to_string(folder.join(FILE)) {
            Ok(source) => source,
            Err(error) => {
                let why = format!("{} can't be read, {error}", folder.join(FILE).display());
                say_error(&mut self.state, panel, &kept(why.clone()));
                return PluginChange::Kept(why);
            }
        };
        if let Err(error) = horizon_hidl::check_syntax(&source) {
            let why = error.to_string();
            say_error(&mut self.state, panel, &kept(why.clone()));
            return PluginChange::Kept(why);
        }
        let built_in = self.plugins[at].built_in();
        let ran = self.load_with(folder.to_path_buf(), built_in, None, panel);
        if ran {
            let name = self.plugin_name(&id);
            say(&mut self.state, panel, &format!("the plugin {name} started again"));
            PluginChange::Restarted
        } else {
            PluginChange::Failed(self.plugin_failure(&id))
        }
    }

    fn plugin_name(&self, id: &str) -> String {
        self.position(id)
            .map_or_else(|| id.to_owned(), |at| self.plugins[at].name().to_owned())
    }

    fn plugin_failure(&self, id: &str) -> String {
        self.position(id)
            .and_then(|at| self.plugins[at].failed().map(str::to_owned))
            .unwrap_or_default()
    }
}
