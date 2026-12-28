//! A terminal application's settings: the C# `TerminalSettings` and `TerminalSettingInfo`.
//!
//! The settings are kept in the terminal section of `settings.hor`, a HIDL file anyone can read and edit
//! (`let settings = { terminal: { theme: "horizon", ... } };`, see `SettingsSections`), shared by Dusk and Hex's
//! terminal page. A missing or invalid file means every setting has its default value, and so does a missing key. An
//! unknown key is kept and written back as it was, for a newer program.
//!
//! Nothing here touches the disk, the environment or a window. Where the C# class is told things by statics (the
//! platform, the editor's palette, the skin's themes, the program's usual theme) the Rust one is told them as
//! arguments, so every platform is testable from every other: a [`Platform`] for the help texts and the settings only
//! one system has, the editor's palette as `matched` for [`TerminalSettings::theme`], the themes as a slice. Reading
//! and keeping the file is the caller's, as text in and text out ([`TerminalSettings::reload`] takes what reads the
//! file; [`TerminalSettings::write_file`] gives what to write).
//!
//! The pieces that need HIDL values (the file, [`TerminalSettings::get`] and [`set`](TerminalSettings::set), the kept
//! unknown keys) are in the `hidl` feature; the settings themselves, their descriptions and the rules they are read by
//! are not. `horizon-ui` depends on this crate, so the settings page uses these types directly: it needs this crate's
//! `hidl` feature for the values, which its own manifest can switch on. The file's other sections (the editor's, the
//! extensions') are `SettingsSections`' in `horizon-ui`, which composes them with [`TerminalSettings::own_entries`] as
//! the terminal's; [`TerminalSettings::write_file`] does the same for a program without `horizon-ui`.
//!
//! Differences from C#, on purpose:
//! - Sets (`plain_profiles`, `completion_tools`) are [`NameSet`]s, compared without regard to ASCII
//!   case and not to the case of other scripts, where C# compares `OrdinalIgnoreCase`.
//! - A kept unknown value that is a function is not kept (it could not be written back).
//! - There is no static `MatchTheme` / `MatchedPaletteChanged`: see [`TerminalSettings::theme`] and
//!   [`TerminalSettings::matched_palette_changed`].

use std::fmt;

use crate::history::DEFAULT_LIMIT;
use crate::intellisense::help::DEFAULT_TOOLS;

/// The file the terminal's settings are in, and the others' sections with them.
pub const FILE: &str = "settings.hor";

/// How long the cursor takes to glide to where it goes unless the settings say, in seconds.
pub const DEFAULT_CURSOR_GLIDE: f32 = 0.036;

/// How far the rows are apart unless the settings say, in lines of the font.
pub const DEFAULT_LINE_SPACING: f32 = 1.2;

/// The themes of the skin the terminals are drawn in when the program knows no better (`TerminalSettings.Themes` falls
/// back to the choices the theme setting is described with).
pub const DEFAULT_THEMES: [&str; 8] = [
    "horizon",
    "dark",
    "graphite",
    "light",
    "midnight",
    "slate",
    "sunset",
    "visual_studio",
];

/// The system the settings are for: the settings and the help texts only some have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Platform {
    pub windows: bool,
    /// A Mac, where the primary shortcut key is Command (`Keyboard.PrimaryIsCommand`).
    pub mac: bool,
}

impl Platform {
    pub const WINDOWS: Self = Self {
        windows: true,
        mac: false,
    };
    pub const MACOS: Self = Self {
        windows: false,
        mac: true,
    };
    pub const LINUX: Self = Self {
        windows: false,
        mac: false,
    };

    /// The system this was built for.
    #[must_use]
    pub const fn current() -> Self {
        Self {
            windows: cfg!(windows),
            mac: cfg!(target_os = "macos"),
        }
    }
}

/// What kind of value a setting is, as an editor shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Flag,
    Number,
    Whole,
    Text,
    Choice,
    List,
}

impl SettingKind {
    /// The word the C# description has for it (`"flag"`, `"number"`, `"whole"`, `"text"`, `"choice"`, `"list"`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Number => "number",
            Self::Whole => "whole",
            Self::Text => "text",
            Self::Choice => "choice",
            Self::List => "list",
        }
    }
}

impl fmt::Display for SettingKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One setting as an editor shows it: its key, its kind, its default value (as HIDL writes it) and a line of help.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalSettingInfo {
    pub key: &'static str,
    pub kind: SettingKind,
    pub default: String,
    pub help: String,
    pub choices: Option<Vec<String>>,
    pub least: f32,
    pub most: f32,
    /// Only a Windows program has the setting: it is read everywhere and written only there.
    pub windows_only: bool,
}

impl TerminalSettingInfo {
    /// What it can be now. The theme is one of the themes of the skin the terminals are drawn in (`themes`), with
    /// `match` first when the program can match its editor's palette (`can_match`); the rest are what they were
    /// described with.
    #[must_use]
    pub fn choices_now(&self, themes: &[String], can_match: bool) -> Option<Vec<String>> {
        if self.key == "theme" {
            let mut choices = Vec::with_capacity(themes.len() + 1);
            if can_match {
                choices.push("match".to_owned());
            }
            choices.extend(themes.iter().cloned());
            return Some(choices);
        }
        self.choices.clone()
    }
}

/// The keys of every setting, in the order they are written.
pub const KEYS: [&str; 29] = [
    "theme",
    "profile",
    "text_scale",
    "line_spacing",
    "scale",
    "scrollback",
    "terminal_minimap",
    "animations",
    "animation_time",
    "cursor_glide",
    "font",
    "wsl",
    "close_on_exit",
    "history",
    "history_size",
    "restore_sessions",
    "shell_integration",
    "clipboard_write",
    "start_in",
    "highlight_line",
    "plain_profiles",
    "completion",
    "completion_tools",
    "highlight_output",
    "copy_on_select",
    "right_click_paste",
    "multi_line_paste_warning",
    "bell",
    "quake_key",
];

/// Whether a key is one of the settings.
#[must_use]
pub fn is_key(key: &str) -> bool {
    KEYS.contains(&key)
}

/// A shortcut as a Mac's keyboard says it (`mac`) or as it was written (`UIShortcutText.Shown`): each stroke of a
/// chord (`Ctrl+K Ctrl+S` is `⌘K ⌘S`) with what is held as glyphs, `⌃⌥⇧⌘` in that order (Ctrl, Super, Win and Cmd are
/// Command, Alt is Option, `RawCtrl` is Control), and the keys that have a symbol of their own as it.
#[must_use]
pub fn shown_shortcut(written: &str, mac: bool) -> String {
    if !mac || written.is_empty() {
        return written.to_owned();
    }
    written
        .split(' ')
        .filter(|stroke| !stroke.is_empty())
        .map(stroke)
        .collect::<Vec<_>>()
        .join(" ")
}

fn stroke(text: &str) -> String {
    let (key, held) = if text.chars().count() > 1 && text.ends_with('+') {
        ("+", &text[..text.len() - 1])
    } else {
        match text.rfind('+') {
            Some(at) => (&text[at + 1..], &text[..at]),
            None => (text, ""),
        }
    };
    let (mut control, mut option, mut shift, mut command) = (false, false, false, false);
    for part in held.split('+').map(str::trim).filter(|part| !part.is_empty()) {
        match part.to_lowercase().as_str() {
            "ctrl" | "control" | "super" | "win" | "cmd" | "command" => command = true,
            "alt" | "option" => option = true,
            "shift" => shift = true,
            "rawctrl" => control = true,
            _ => {}
        }
    }
    let mut built = String::new();
    for (held, glyph) in [(control, '⌃'), (option, '⌥'), (shift, '⇧'), (command, '⌘')] {
        if held {
            built.push(glyph);
        }
    }
    let key = key.trim();
    built.push_str(match key.to_lowercase().as_str() {
        "enter" | "return" => "↩",
        "backspace" => "⌫",
        "delete" | "del" => "⌦",
        "escape" | "esc" => "⎋",
        "tab" => "⇥",
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "pageup" => "⇞",
        "pagedown" => "⇟",
        "home" => "↖",
        "end" => "↘",
        _ => key,
    });
    built
}

/// Help text for `text_scale`, with the shortcuts as the platform's primary modifier writes them.
#[must_use]
pub fn zoom_help(mac: bool) -> String {
    format!(
        "How big the terminals' text is, {} and {} change it.",
        shown_shortcut("Ctrl+Shift+=", mac),
        shown_shortcut("Ctrl+Shift+-", mac)
    )
}

/// Every setting, for an editor's completion, hover and form, and api.hor. The help is the platform's own where it
/// differs; the settings only one system has are in it with `windows_only` set, and a writer leaves them out.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn described(platform: Platform) -> Vec<TerminalSettingInfo> {
    let Platform { windows, mac } = platform;
    let pick = |on_windows: &str, elsewhere: &str| if windows { on_windows } else { elsewhere }.to_owned();
    let info = |key: &'static str, kind: SettingKind, default: &str, help: String| TerminalSettingInfo {
        key,
        kind,
        default: default.to_owned(),
        help,
        choices: None,
        least: 0.0,
        most: 0.0,
        windows_only: false,
    };
    let ranged = |mut info: TerminalSettingInfo, least: f32, most: f32| {
        info.least = least;
        info.most = most;
        info
    };
    let choices = |mut info: TerminalSettingInfo, choices: &[&str]| {
        info.choices = Some(choices.iter().map(|c| (*c).to_owned()).collect());
        info
    };
    use SettingKind::{Choice, Flag, List, Number, Text, Whole};
    let tools = DEFAULT_TOOLS
        .iter()
        .map(|tool| format!("\"{tool}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut wsl = info("wsl", Flag, "true", "Whether the WSL distributions are asked for as profiles.".to_owned());
    wsl.windows_only = true;

    vec![
        choices(
            info("theme", Choice, "\"horizon\"", "The colours Dusk is drawn in, its terminals' sixteen colours made from them.".to_owned()),
            &DEFAULT_THEMES,
        ),
        info(
            "profile",
            Text,
            "\"\"",
            pick(
                "The id of the shell a new tab opens with (pwsh, powershell, cmd, git_bash, wsl:Ubuntu), empty for the first one found.",
                "The id of the shell a new tab opens with (zsh, bash, fish), empty for the first one found.",
            ),
        ),
        ranged(info("text_scale", Number, "0.16", zoom_help(mac)), 0.06, 0.6),
        ranged(info("line_spacing", Number, "1.2", "How far the rows of a terminal are apart, 1 for as close as the font has them.".to_owned()), 1.0, 2.0),
        ranged(
            info("scale", Number, "1", "Dusk's interface size, how big the whole window is drawn, its title bar, tabs and bars, on top of the scale the system has for the screen. 1 for 100%. The terminals' text has its own size on top of it.".to_owned()),
            0.5,
            3.0,
        ),
        ranged(info("scrollback", Whole, "5000", "How many rows every terminal keeps of what went off the top.".to_owned()), 0.0, 100_000.0),
        info("terminal_minimap", Flag, "false", "Whether every terminal has its rows drawn small down its right, the code editor's minimap for what went off the top. The rows in sight are under a slider that's dragged to scroll, a click anywhere else goes there, and the prompts are marked by how their commands ended.".to_owned()),
        info("animations", Flag, "true", "Whether anything moves, splits sliding open, tabs sliding over, a tab folding away, the cursor's glide.".to_owned()),
        ranged(info("animation_time", Number, "0.16", "How long each of those takes, in seconds.".to_owned()), 0.02, 1.0),
        ranged(info("cursor_glide", Number, "0.036", "How long the cursor takes to glide to where it goes, in seconds, 0 for it jumping there. It jumps anyway with the animations off.".to_owned()), 0.0, 0.3),
        info("font", Text, "\"hack\"", "The font the terminals write in, a folder of Assets/fonts, empty for the skin's.".to_owned()),
        wsl,
        info("close_on_exit", Flag, "true", "Whether a pane closes by itself when its shell ends well. One that ended with an error stays, to be read, and Enter starts it again.".to_owned()),
        info("history", Flag, "true", "Whether Up and Down step the history of the lines run in every shell, kept in history.txt. Off, they are the shell's own.".to_owned()),
        ranged(info("history_size", Whole, &DEFAULT_LIMIT.to_string(), "How many lines the history keeps.".to_owned()), 10.0, 100_000.0),
        info("restore_sessions", Flag, "true", "Whether the tabs that were open come back on the next start.".to_owned()),
        info(
            "shell_integration",
            Flag,
            "true",
            pick(
                "Whether PowerShell and bash are started with a script that has them say where their prompts and commands are, for the blocks, the jumps between commands and the colours of the line. Nothing is written into a profile.",
                "Whether zsh and bash are started with a script that has them say where their prompts and commands are, for the blocks, the jumps between commands and the colours of the line. Nothing is written into a profile.",
            ),
        ),
        info("clipboard_write", Flag, "false", "Whether a program may set the clipboard (OSC 52, a yank in vim over SSH). Off, a program could put anything on it.".to_owned()),
        choices(
            info("start_in", Choice, "\"workspace\"", "Where a new terminal starts in Hex, the workspace's folder or the folder of the file on screen.".to_owned()),
            &["workspace", "file"],
        ),
        info(
            "highlight_line",
            Flag,
            "true",
            pick(
                "Whether what is typed at a prompt is coloured as it is typed, a command green when it is there and red when it isn't, flags, strings and variables, and paths that exist underlined. PSReadLine's own colours are kept.",
                "Whether what is typed at a prompt is coloured as it is typed, a command green when it is there and red when it isn't, flags, strings and variables, and paths that exist underlined.",
            ),
        ),
        info(
            "plain_profiles",
            List,
            "[]",
            pick(
                "The profiles whose typed line is left alone, by id (pwsh, cmd, wsl:Ubuntu).",
                "The profiles whose typed line is left alone, by id (zsh, bash, fish).",
            ),
        ),
        info(
            "completion",
            Flag,
            "true",
            pick(
                "Whether cmd and bash get a list of the files and commands that fit what is being typed, tab takes one, escape puts it away. PowerShell does files and commands itself, it gets the tools' words below. fish is left to itself.",
                "Whether bash and zsh get a list of the files and commands that fit what is being typed, tab takes one, escape puts it away. fish is left to itself.",
            ),
        ),
        info("completion_tools", List, &format!("[{tools}]"), "The tools whose subcommands and flags are completed out of what their --help says, and git's branches, remotes and changed files. Only these are ever run for it, a script that doesn't know --help would just run.".to_owned()),
        info("highlight_output", Flag, "false", "Whether what programs write is coloured by what it looks like where they left it plain, paths, errors and warnings, diffs, stack frames, numbers.".to_owned()),
        info("copy_on_select", Flag, "false", "Whether a selection is copied the moment it is made.".to_owned()),
        info("right_click_paste", Flag, "false", "Whether a right click pastes. With something selected it copies that.".to_owned()),
        info("multi_line_paste_warning", Flag, "true", "Whether you are asked before several lines are pasted into a shell that runs each of them at once.".to_owned()),
        choices(
            info("bell", Choice, "\"flash\"", "What the bell does.".to_owned()),
            &["flash", "sound", "none"],
        ),
        info(
            "quake_key",
            Text,
            "\"\"",
            if windows {
                "A key anywhere in Windows that drops Dusk's window from the top of the screen and takes it back up (Ctrl+`, F12), empty for none.".to_owned()
            } else {
                format!(
                    "A global shortcut that drops Dusk's window from the top of the screen and takes it back up ({}, F12), empty for none.",
                    shown_shortcut("Ctrl+`", mac)
                )
            },
        ),
    ]
}

/// A set of names compared without regard to (ASCII) case, the first spelling kept: the profiles and tools a
/// setting lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameSet(Vec<String>);

impl NameSet {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_names<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Self {
        let mut set = Self::new();
        for name in names {
            set.insert(name.as_ref());
        }
        set
    }

    /// Puts a name in, `false` if one that is the same but for case was there.
    pub fn insert(&mut self, name: &str) -> bool {
        if self.contains(name) {
            return false;
        }
        self.0.push(name.to_owned());
        true
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|have| !have.eq_ignore_ascii_case(name));
        self.0.len() != before
    }

    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.0.iter().any(|have| have.eq_ignore_ascii_case(name))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The names in the order they were put in.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// The names the way a setting lists them: in order, without regard to case (`Order(OrdinalIgnoreCase)`).
    #[must_use]
    pub fn ordered(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.iter().collect();
        names.sort_by_key(|name| name.to_ascii_uppercase());
        names
    }
}

/// A terminal application's settings, every one with the default its description says.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalSettings {
    theme: String,
    usual_theme: String,
    last_matched: Option<String>,
    /// The id of the profile a new tab opens with, empty for the first one found.
    pub profile: String,
    /// The scale of the terminals' text, Hack at 0.16 reads well at a window of 1600 by 900.
    pub text_scale: f32,
    /// How far the rows are apart, in lines of the font.
    pub line_spacing: f32,
    /// How big the window's own parts (the tabs, the bars) are drawn, Dusk's.
    pub scale: f32,
    /// How many rows every terminal keeps of what went off the top.
    pub scrollback: i32,
    /// Whether every terminal has its rows drawn small down its right (the key is `terminal_minimap`).
    pub minimap: bool,
    /// Whether anything moves, and how long each takes.
    pub animations: bool,
    pub animation_time: f32,
    /// How long the cursor takes to glide most of the way to its next cell, 0 for it jumping there.
    pub cursor_glide: f32,
    /// The font the terminals write in, a folder of Assets/fonts, empty for the skin's.
    pub font: String,
    /// Whether the WSL distributions are asked for as profiles (a Windows setting).
    pub wsl: bool,
    /// Whether a pane closes by itself when its shell ends well.
    pub close_on_exit: bool,
    /// Whether Up and Down step through the program's own history of the lines run, and how many lines it keeps.
    pub history: bool,
    pub history_size: i32,
    /// Whether shells are started with the script that has them say their marks and their folder.
    pub shell_integration: bool,
    /// Whether a program may set the clipboard (OSC 52), off unless somebody says.
    pub clipboard_write: bool,
    /// Whether the tabs that were open come back on the next start.
    pub restore_sessions: bool,
    /// Where a new terminal starts in Hex, the workspace's folder or the folder of the file on screen.
    pub start_in: String,
    /// Whether what is typed at a prompt is coloured as it is typed.
    pub highlight_line: bool,
    /// The profiles whose typed line is left the shell's own colours, by id.
    pub plain_profiles: NameSet,
    /// Whether cmd and bash get a list of the files and commands that fit what is being typed.
    pub completion: bool,
    /// The tools whose words are completed out of their own --help, the only ones that are ever run for it.
    pub completion_tools: NameSet,
    /// Whether what programs write is coloured by what it looks like.
    pub highlight_output: bool,
    /// Whether a selection is copied the moment it is made, and a right click pastes.
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    /// Whether somebody is asked before a paste of several lines that the shell would run one by one.
    pub multi_line_paste_warning: bool,
    /// What the bell does, `flash`, `sound` or `none`.
    pub bell: String,
    /// The key that drops Dusk's window from the top of the screen and takes it back up, empty for none.
    pub quake_key: String,
    #[cfg(feature = "hidl")]
    extra: Vec<(String, horizon_hidl::Value)>,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self::new(Platform::current())
    }
}

impl TerminalSettings {
    /// Every setting at its default for `platform` and the usual theme, `horizon`.
    #[must_use]
    pub fn new(platform: Platform) -> Self {
        Self::with_theme_defaults(platform, "horizon", false)
    }

    /// As [`new`](Self::new), for a program whose usual theme is another (Hex's is its Solstice) and one that
    /// matches its editor's palette until a theme is chosen (`match_by_default`).
    #[must_use]
    pub fn with_theme_defaults(platform: Platform, usual_theme: &str, match_by_default: bool) -> Self {
        Self {
            theme: if match_by_default { "match" } else { usual_theme }.to_owned(),
            usual_theme: usual_theme.to_owned(),
            last_matched: None,
            profile: String::new(),
            text_scale: 0.16,
            line_spacing: DEFAULT_LINE_SPACING,
            scale: 1.0,
            scrollback: 5000,
            minimap: false,
            animations: true,
            animation_time: 0.16,
            cursor_glide: DEFAULT_CURSOR_GLIDE,
            font: "hack".to_owned(),
            wsl: platform.windows,
            close_on_exit: true,
            history: true,
            history_size: i32::try_from(DEFAULT_LIMIT).unwrap_or(1000),
            shell_integration: true,
            clipboard_write: false,
            restore_sessions: true,
            start_in: "workspace".to_owned(),
            highlight_line: true,
            plain_profiles: NameSet::new(),
            completion: true,
            completion_tools: NameSet::from_names(DEFAULT_TOOLS),
            highlight_output: false,
            copy_on_select: false,
            right_click_paste: false,
            multi_line_paste_warning: true,
            bell: "flash".to_owned(),
            quake_key: String::new(),
            #[cfg(feature = "hidl")]
            extra: Vec::new(),
        }
    }

    /// The selected theme as saved in settings, including the `match` choice.
    #[must_use]
    pub fn theme_choice(&self) -> &str {
        &self.theme
    }

    pub fn set_theme_choice(&mut self, theme: impl Into<String>) {
        self.theme = theme.into();
    }

    /// The palette in use: the theme chosen, or for `match` the editor's palette (`matched`, what the program's editor
    /// says its terminal palette is) when there is one that is not `match` itself, the usual theme when there isn't.
    #[must_use]
    pub fn theme<'a>(&'a self, matched: Option<&'a str>) -> &'a str {
        if self.theme != "match" {
            return &self.theme;
        }
        match matched {
            Some(palette) if !palette.is_empty() && palette != "match" => palette,
            _ => &self.usual_theme,
        }
    }

    /// The theme a terminal is in when the settings say none: the program's usual one.
    #[must_use]
    pub fn usual_theme(&self) -> &str {
        &self.usual_theme
    }

    /// What the theme setting can be: the skin's themes, with `match` first when the program can match its editor.
    #[must_use]
    pub fn theme_choices(themes: &[String], can_match: bool) -> Vec<String> {
        let mut choices = Vec::with_capacity(themes.len() + 1);
        if can_match {
            choices.push("match".to_owned());
        }
        choices.extend(themes.iter().cloned());
        choices
    }

    /// Says whether the editor's palette is another than the last this was told, and remembers it: what a program
    /// asks when its editor's palette changes, to apply it to the terminals that match it (`MatchThemeChanged`). The
    /// first palette it is told is a change; the same one again is not.
    pub fn matched_palette_changed(&mut self, matched: Option<&str>) -> bool {
        if self.last_matched.as_deref() == matched {
            return false;
        }
        self.last_matched = matched.map(str::to_owned);
        true
    }

    /// The scale of the text clamped as it is read.
    #[must_use]
    pub fn clamp_text_scale(value: f32) -> f32 {
        value.clamp(0.06, 0.6)
    }
}

#[cfg(feature = "hidl")]
pub use hidl_values::{SettingsReadError, TERMINAL_SECTION, own_help, read_settings_text, section_of};

/// The settings read from and written as HIDL values: what a settings file has and the unknown
/// keys that are kept.
#[cfg(feature = "hidl")]
mod hidl_values {
    use super::{KEYS, NameSet, Platform, TerminalSettings, described, is_key};
    use horizon_hidl::{DataError, Value, read_declarations};

    /// The name of the terminal's section in the settings file.
    pub const TERMINAL_SECTION: &str = "terminal";
    const SECTIONS: [&str; 3] = [TERMINAL_SECTION, "editor", "extensions"];

    /// A settings file that doesn't read: what is wrong with it and where (line and column from 1, 0 for the whole
    /// file).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct SettingsReadError {
        pub message: String,
        pub line: usize,
        pub column: usize,
    }

    impl std::fmt::Display for SettingsReadError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            if self.line > 0 {
                write!(f, "{} (line {}, column {})", self.message, self.line, self.column)
            } else {
                f.write_str(&self.message)
            }
        }
    }

    impl std::error::Error for SettingsReadError {}

    /// The file is data, and nothing in it runs.
    fn declared(text: &str) -> Result<Vec<(String, Value)>, DataError> {
        read_declarations("settings", text)
    }

    fn is_sectioned(settings: &[(String, Value)]) -> bool {
        settings
            .iter()
            .any(|(name, value)| SECTIONS.contains(&name.as_str()) && matches!(value, Value::Object(_)))
    }

    fn unwrapped(text: &str) -> Option<Vec<(String, Value)>> {
        let globals = declared(&format!("let settings = {{\n{text}\n}};")).ok()?;
        match globals.into_iter().find(|(name, _)| name == "settings") {
            Some((_, Value::Object(settings))) if is_sectioned(&settings) => Some(settings),
            _ => None,
        }
    }

    /// The settings object a file's text declares (`SettingsSections.ReadText`). A file without the `settings` object
    /// round it is read too: sections declared at the top, or only the inside of the object.
    ///
    /// # Errors
    /// Says what is wrong when the text declares no settings or has something in it that isn't data, with the place.
    pub fn read_settings_text(text: &str) -> Result<Vec<(String, Value)>, SettingsReadError> {
        let globals = match declared(text) {
            Ok(globals) => globals,
            Err(error) => {
                return unwrapped(text).ok_or(SettingsReadError {
                    message: error.message,
                    line: error.line,
                    column: error.column,
                });
            }
        };
        if let Some((_, Value::Object(settings))) = globals.iter().find(|(name, _)| name == "settings") {
            return Ok(settings.clone());
        }
        let loose: Vec<(String, Value)> = SECTIONS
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
        unwrapped(text).ok_or(SettingsReadError {
            message: "it has to declare settings with an editor section, like let settings = { editor: { tab_size: 4 } };"
                .to_owned(),
            line: 0,
            column: 0,
        })
    }

    /// A section of a settings object; the whole of an old object (the terminal's keys at the top) for the terminal's.
    #[must_use]
    pub fn section_of(settings: &[(String, Value)], name: &str) -> Vec<(String, Value)> {
        match settings.iter().find(|(key, _)| key == name) {
            Some((_, Value::Object(section))) => section.clone(),
            _ if name == TERMINAL_SECTION && !is_sectioned(settings) => settings.to_vec(),
            _ => Vec::new(),
        }
    }

    /// The help line over one key of a section the terminal knows (a `help` callback for composing a file).
    #[must_use]
    pub fn own_help(section: &str, key: &str, platform: Platform) -> Option<String> {
        if section != TERMINAL_SECTION {
            return None;
        }
        described(platform).into_iter().find(|setting| setting.key == key).map(|setting| setting.help)
    }

    fn number(value: f32) -> Value {
        // the shortest text that reads back as the same f32, as C# writes a float
        Value::Number(value.to_string().parse::<f64>().unwrap_or_else(|_| f64::from(value)))
    }

    fn names(set: &NameSet) -> Value {
        Value::Array(set.ordered().into_iter().map(|name| Value::String(name.to_owned())).collect())
    }

    fn number_of(values: &[(String, Value)], key: &str, otherwise: f32) -> f32 {
        match values.iter().find(|(k, _)| k == key) {
            Some((_, Value::Number(n))) => *n as f32,
            _ => otherwise,
        }
    }

    fn flag_of(values: &[(String, Value)], key: &str, otherwise: bool) -> bool {
        match values.iter().find(|(k, _)| k == key) {
            Some((_, Value::Bool(b))) => *b,
            _ => otherwise,
        }
    }

    fn text_of(values: &[(String, Value)], key: &str, otherwise: &str) -> String {
        match values.iter().find(|(k, _)| k == key) {
            Some((_, Value::String(s))) => s.clone(),
            _ => otherwise.to_owned(),
        }
    }

    fn list_of(values: &[(String, Value)], key: &str, keep: impl Fn(&str) -> bool) -> Option<NameSet> {
        match values.iter().find(|(k, _)| k == key) {
            Some((_, Value::Array(items))) => {
                let mut set = NameSet::new();
                for item in items {
                    if let Value::String(name) = item {
                        if keep(name) {
                            set.insert(name);
                        }
                    }
                }
                Some(set)
            }
            _ => None,
        }
    }

    impl TerminalSettings {
        /// Takes the settings out of an object, what it doesn't say staying as it was (`TerminalSettings.Read`). A
        /// value of the wrong kind is ignored, a number is clamped to what the setting is described with, a bell that
        /// isn't `flash`, `sound` or `none` is ignored, and a key that is not a setting is kept as it is.
        pub fn read(&mut self, values: &[(String, Value)]) {
            self.theme = text_of(values, "theme", &self.theme);
            self.profile = text_of(values, "profile", &self.profile);
            self.text_scale = number_of(values, "text_scale", self.text_scale).clamp(0.06, 0.6);
            self.line_spacing = number_of(values, "line_spacing", self.line_spacing).clamp(1.0, 2.0);
            self.scale = number_of(values, "scale", self.scale).clamp(0.5, 3.0);
            self.scrollback = number_of(values, "scrollback", self.scrollback as f32).clamp(0.0, 100_000.0) as i32;
            self.minimap = flag_of(values, "terminal_minimap", self.minimap);
            self.animations = flag_of(values, "animations", self.animations);
            self.animation_time = number_of(values, "animation_time", self.animation_time).clamp(0.02, 1.0);
            self.cursor_glide = number_of(values, "cursor_glide", self.cursor_glide).clamp(0.0, 0.3);
            self.font = text_of(values, "font", &self.font);
            self.wsl = flag_of(values, "wsl", self.wsl);
            self.close_on_exit = flag_of(values, "close_on_exit", self.close_on_exit);
            self.history = flag_of(values, "history", self.history);
            self.history_size =
                number_of(values, "history_size", self.history_size as f32).clamp(10.0, 100_000.0) as i32;
            self.restore_sessions = flag_of(values, "restore_sessions", self.restore_sessions);
            self.clipboard_write = flag_of(values, "clipboard_write", self.clipboard_write);
            self.shell_integration = flag_of(values, "shell_integration", self.shell_integration);
            self.start_in = text_of(values, "start_in", &self.start_in);
            self.highlight_line = flag_of(values, "highlight_line", self.highlight_line);
            self.completion = flag_of(values, "completion", self.completion);
            self.highlight_output = flag_of(values, "highlight_output", self.highlight_output);
            self.copy_on_select = flag_of(values, "copy_on_select", self.copy_on_select);
            self.right_click_paste = flag_of(values, "right_click_paste", self.right_click_paste);
            self.multi_line_paste_warning = flag_of(values, "multi_line_paste_warning", self.multi_line_paste_warning);
            let bell = text_of(values, "bell", &self.bell);
            if matches!(bell.as_str(), "flash" | "sound" | "none") {
                self.bell = bell;
            }
            self.quake_key = text_of(values, "quake_key", &self.quake_key);
            if let Some(set) = list_of(values, "plain_profiles", |_| true) {
                self.plain_profiles = set;
            }
            if let Some(set) = list_of(values, "completion_tools", |name| !name.is_empty()) {
                self.completion_tools = set;
            }
            for (key, value) in values {
                if is_key(key) || matches!(value, Value::Function(_)) {
                    continue;
                }
                match self.extra.iter_mut().find(|(have, _)| have == key) {
                    Some((_, kept)) => *kept = value.clone(),
                    None => self.extra.push((key.clone(), value.clone())),
                }
            }
        }

        /// Reads the terminal's section of a settings file's text. Nothing changes when it doesn't read.
        ///
        /// # Errors
        /// The text declares no settings, or something in it isn't data.
        pub fn read_text(&mut self, text: &str) -> Result<(), SettingsReadError> {
            let settings = read_settings_text(text)?;
            self.read(&section_of(&settings, TERMINAL_SECTION));
            Ok(())
        }

        /// Reads the file again with `read_file`, which says its text, `Ok(None)` for a file that isn't there and the
        /// reason for one that can't be read. A missing file leaves the settings as they are and is `true`; one that
        /// doesn't read leaves them as they are too and is `false` with the reason (`Reload`).
        ///
        /// # Errors
        /// The reason the file doesn't read.
        pub fn reload(
            &mut self,
            read_file: impl FnOnce() -> Result<Option<String>, String>,
        ) -> Result<(), String> {
            match read_file()? {
                None => Ok(()),
                Some(text) => self.read_text(&text).map_err(|error| error.to_string()),
            }
        }

        /// One setting by its key, or a kept unknown key's value; `None` for neither.
        #[must_use]
        pub fn get(&self, key: &str) -> Option<Value> {
            Some(match key {
                "theme" => Value::String(self.theme.clone()),
                "profile" => Value::String(self.profile.clone()),
                "text_scale" => number(self.text_scale),
                "line_spacing" => number(self.line_spacing),
                "scale" => number(self.scale),
                "scrollback" => Value::Number(f64::from(self.scrollback)),
                "terminal_minimap" => Value::Bool(self.minimap),
                "animations" => Value::Bool(self.animations),
                "animation_time" => number(self.animation_time),
                "cursor_glide" => number(self.cursor_glide),
                "font" => Value::String(self.font.clone()),
                "wsl" => Value::Bool(self.wsl),
                "close_on_exit" => Value::Bool(self.close_on_exit),
                "history" => Value::Bool(self.history),
                "history_size" => Value::Number(f64::from(self.history_size)),
                "restore_sessions" => Value::Bool(self.restore_sessions),
                "clipboard_write" => Value::Bool(self.clipboard_write),
                "shell_integration" => Value::Bool(self.shell_integration),
                "start_in" => Value::String(self.start_in.clone()),
                "highlight_line" => Value::Bool(self.highlight_line),
                "plain_profiles" => names(&self.plain_profiles),
                "completion" => Value::Bool(self.completion),
                "completion_tools" => names(&self.completion_tools),
                "highlight_output" => Value::Bool(self.highlight_output),
                "copy_on_select" => Value::Bool(self.copy_on_select),
                "right_click_paste" => Value::Bool(self.right_click_paste),
                "multi_line_paste_warning" => Value::Bool(self.multi_line_paste_warning),
                "bell" => Value::String(self.bell.clone()),
                "quake_key" => Value::String(self.quake_key.clone()),
                _ => return self.extra.iter().find(|(have, _)| have == key).map(|(_, value)| value.clone()),
            })
        }

        /// One setting set by its key; `false` for a key that isn't a setting.
        pub fn set(&mut self, key: &str, value: Value) -> bool {
            if !is_key(key) {
                return false;
            }
            self.read(&[(key.to_owned(), value)]);
            true
        }

        /// The kept keys that are not settings, in the order they were read.
        #[must_use]
        pub fn extra(&self) -> &[(String, Value)] {
            &self.extra
        }

        /// The terminal's section as it is written: every setting (not the Windows ones elsewhere) with its help, then
        /// the kept keys ordered by key. This is what `SettingsSections.compose` of `horizon-ui` takes for the
        /// `terminal` section.
        #[must_use]
        pub fn own_entries(&self, platform: Platform) -> Vec<(String, Value, Option<String>)> {
            let mut entries = Vec::with_capacity(KEYS.len() + self.extra.len());
            for setting in described(platform) {
                if setting.windows_only && !platform.windows {
                    continue;
                }
                if let Some(value) = self.get(setting.key) {
                    entries.push((setting.key.to_owned(), value, Some(setting.help)));
                }
            }
            let mut extra: Vec<&(String, Value)> = self.extra.iter().collect();
            extra.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            for (key, value) in extra {
                entries.push((key.clone(), value.clone(), None));
            }
            entries
        }

        /// The terminal's section alone as a file, for telling whether a read of the file changed any of the settings
        /// (`OwnText`).
        #[must_use]
        pub fn own_text(&self, platform: Platform) -> String {
            let mut out = String::from("let terminal = {\n");
            for (key, value, help) in self.own_entries(platform) {
                if let Some(help) = help {
                    for line in help.lines() {
                        out.push_str("    // ");
                        out.push_str(line);
                        out.push('\n');
                    }
                }
                out.push_str(&format!("    {}: {},\n", written_key(&key), indented(&horizon_hidl::write_value(&value), 1)));
            }
            out.push_str("};\n");
            out
        }

        /// The settings file's text with the terminal's section as these settings, the other sections as `kept` has
        /// them (the settings object the file has now, none when there is no file), with every kept key's help from
        /// `help` (`SettingsSections.Write`). The same shape as `horizon-ui`'s `SettingsSections::compose`.
        #[must_use]
        pub fn write_file(&self, platform: Platform, kept: &[(String, Value)]) -> String {
            let mut out = String::new();
            out.push_str("// Hex's settings for the editor (Dawn) and the terminal (Dusk), one section each. Hex writes this file when a\n");
            out.push_str("// setting changes in the Settings window and reloads it when it is saved. You can edit it by hand. A missing key\n");
            out.push_str("// uses its default value.\n");
            out.push_str("#define dusk\n#define hex_settings\nlet settings = {\n");
            let mut names: Vec<String> = SECTIONS.iter().map(|s| (*s).to_owned()).collect();
            if is_sectioned(kept) {
                names.extend(
                    kept.iter()
                        .filter(|(_, value)| matches!(value, Value::Object(_)))
                        .map(|(name, _)| name.clone()),
                );
            }
            let mut written: Vec<String> = Vec::new();
            for name in names {
                if written.contains(&name) {
                    continue;
                }
                written.push(name.clone());
                let entries: Vec<(String, Value, Option<String>)> = if name == TERMINAL_SECTION {
                    self.own_entries(platform)
                } else {
                    let section = section_of(kept, &name);
                    if section.is_empty() && !kept.iter().any(|(key, _)| *key == name) {
                        continue;
                    }
                    section.into_iter().map(|(key, value)| (key, value, None)).collect()
                };
                match name.as_str() {
                    "terminal" => comment(&mut out, 1, "Terminal settings, for Dusk and Dawn's terminal page."),
                    "editor" => comment(&mut out, 1, "Editor settings, for Dawn."),
                    "extensions" => comment(&mut out, 1, "Extension settings, by extension id."),
                    _ => {}
                }
                out.push_str(&format!("    {}: ", written_key(&name)));
                if entries.is_empty() {
                    out.push_str("{},\n");
                    continue;
                }
                out.push_str("{\n");
                for (key, value, help) in &entries {
                    if let Some(help) = help.as_deref().filter(|h| !h.is_empty()) {
                        comment(&mut out, 2, help);
                    }
                    out.push_str(&format!(
                        "        {}: {},\n",
                        written_key(key),
                        indented(&horizon_hidl::write_value(value), 2)
                    ));
                }
                out.push_str("    },\n");
            }
            out.push_str("};\n");
            out
        }
    }

    fn comment(out: &mut String, depth: usize, text: &str) {
        for line in text.lines() {
            out.push_str(&"    ".repeat(depth));
            out.push_str("// ");
            out.push_str(line);
            out.push('\n');
        }
    }

    fn written_key(key: &str) -> String {
        let plain = key.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if plain {
            key.to_owned()
        } else {
            format!("\"{}\"", key.replace('\\', "\\\\").replace('"', "\\\""))
        }
    }

    fn indented(text: &str, depth: usize) -> String {
        text.replace('\n', &format!("\n{}", "    ".repeat(depth)))
    }
}
