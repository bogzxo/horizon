//! The commands of a terminal application and the keys they are on: the C# `TerminalCommands`, `TerminalCommand`
//! and `TerminalShortcut`.
//!
//! A command is something the application can do by name (`new_tab`), with a title for the palette and the menus,
//! what it does, the key it is on as a keys file writes it (`Ctrl+Shift+T`, empty for none) and whoever registered it
//! (an extension, or nobody for the application's own). The name is the command's stable id: it is how a keys file,
//! a palette and an extension refer to it, and it is compared without regard to ASCII case.
//!
//! Keys files are HIDL (`let keys = { new_tab: "Ctrl+Shift+T" };`), read one over the other (the ones that come with
//! the program, then the user's), and they win over the key a command asks for when it is registered, so a key
//! moved in a file stays moved whatever registers it, now or later. The file format is the C# one and is read and
//! written with `horizon-hidl` (the `hidl` feature); without it everything here but the files works.
//!
//! Nothing here reads the keyboard or the disk on its own: [`TerminalCommands::match_press`] says which command a
//! press is and the application decides when to ask, and keys files are given as text
//! ([`TerminalCommands::load_keys_texts`]) or as paths the caller names ([`TerminalCommands::load_keys`]).
//!
//! Differences from C#, on purpose:
//! - Keys the terminal never receives (keypad, caps lock, media keys and so on) are not shortcut keys, where C#
//!   accepts any name of its key enum. The long names the C# enum has for the keys a terminal does get (`Delete`,
//!   `Escape`, `PageUp`, `Minus`, `Number1`, `F13` ...) are read, and written the short way.
//! - The registry keeps its own `primary_is_command` (a Mac, where Ctrl in a shortcut is Command) instead of asking a
//!   global, so it can be tested for either platform; it starts as the platform the program was built for.
//! - Problems are queued for [`TerminalCommands::take_problems`] as well as given to a callback, and the change
//!   callback only fires when something changed (an owner with no commands left nothing to announce).
//! - A command's action is a closure that need not be `Send`: what it runs may live on one thread only.

use std::fmt;

use crate::{Key, Modifiers};

// ----- Keys ------------------------------------------------------------------------------------------------------------

/// A key a shortcut can name.
///
/// `Char` holds a letter (upper case), a digit, or one of the punctuation keys ``- = / \ [ ] , . ; ' ` ``.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortcutKey {
    Char(char),
    F(u8),
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Tab,
    Enter,
    Escape,
    Backspace,
    Delete,
    Insert,
    Space,
}

/// The keys written as what they type, or shorter than the C# key enum calls them.
const NAMED: [(&str, ShortcutKey); 15] = [
    ("Del", ShortcutKey::Delete),
    ("Esc", ShortcutKey::Escape),
    ("-", ShortcutKey::Char('-')),
    ("=", ShortcutKey::Char('=')),
    ("/", ShortcutKey::Char('/')),
    ("\\", ShortcutKey::Char('\\')),
    ("[", ShortcutKey::Char('[')),
    ("]", ShortcutKey::Char(']')),
    (",", ShortcutKey::Char(',')),
    (".", ShortcutKey::Char('.')),
    (";", ShortcutKey::Char(';')),
    ("'", ShortcutKey::Char('\'')),
    ("`", ShortcutKey::Char('`')),
    ("PgUp", ShortcutKey::PageUp),
    ("PgDn", ShortcutKey::PageDown),
];

/// The words for the keys that have no character, in the order a completion lists them.
const WORDS: [(&str, ShortcutKey); 11] = [
    ("Up", ShortcutKey::Up),
    ("Down", ShortcutKey::Down),
    ("Left", ShortcutKey::Left),
    ("Right", ShortcutKey::Right),
    ("Home", ShortcutKey::Home),
    ("End", ShortcutKey::End),
    ("Tab", ShortcutKey::Tab),
    ("Enter", ShortcutKey::Enter),
    ("Space", ShortcutKey::Space),
    ("Backspace", ShortcutKey::Backspace),
    ("Insert", ShortcutKey::Insert),
];

/// What the C# key enum calls the keys above (and the punctuation), which a keys file may also say.
const LONG_NAMES: [(&str, ShortcutKey); 15] = [
    ("Delete", ShortcutKey::Delete),
    ("Escape", ShortcutKey::Escape),
    ("PageUp", ShortcutKey::PageUp),
    ("PageDown", ShortcutKey::PageDown),
    ("Minus", ShortcutKey::Char('-')),
    ("Equal", ShortcutKey::Char('=')),
    ("Slash", ShortcutKey::Char('/')),
    ("BackSlash", ShortcutKey::Char('\\')),
    ("LeftBracket", ShortcutKey::Char('[')),
    ("RightBracket", ShortcutKey::Char(']')),
    ("Comma", ShortcutKey::Char(',')),
    ("Period", ShortcutKey::Char('.')),
    ("Semicolon", ShortcutKey::Char(';')),
    ("Apostrophe", ShortcutKey::Char('\'')),
    ("GraveAccent", ShortcutKey::Char('`')),
];

impl ShortcutKey {
    /// The key a name says, as a keys file writes it, or `None` for a name that isn't one. A name is read without
    /// regard to case.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        for (written, key) in NAMED.iter().chain(&WORDS).chain(&LONG_NAMES) {
            if written.eq_ignore_ascii_case(name) {
                return Some(*key);
            }
        }
        let mut chars = name.chars();
        let (Some(first), None) = (chars.next(), chars.next()) else {
            return Self::long_form(name);
        };
        if first.is_ascii_digit() {
            return Some(Self::Char(first));
        }
        if first.is_ascii_alphabetic() {
            return Some(Self::Char(first.to_ascii_uppercase()));
        }
        None
    }

    /// `F1` to `F24`, and `Number0` to `Number9`, as the C# key enum has them.
    fn long_form(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        if let Some(number) = lower.strip_prefix('f') {
            let plain = number.bytes().all(|b| b.is_ascii_digit()) && !number.starts_with('0');
            return match number.parse::<u8>() {
                Ok(n @ 1..=24) if plain => Some(Self::F(n)),
                _ => None,
            };
        }
        let digit = lower.strip_prefix("number")?;
        let mut chars = digit.chars();
        match (chars.next(), chars.next()) {
            (Some(d), None) if d.is_ascii_digit() => Some(Self::Char(d)),
            _ => None,
        }
    }

    /// The key a terminal input key is, `None` for one that no shortcut can name.
    ///
    /// A `+` is the shifted `=` of a US keyboard, which is what `Ctrl+Shift++` means in a keys file, so it is the `=`
    /// key (the modifiers say whether Shift was held).
    #[must_use]
    pub fn from_input(key: Key) -> Option<Self> {
        Some(match key {
            Key::Char(' ') => Self::Space,
            Key::Char('+') => Self::Char('='),
            Key::Char(c) => match c.to_ascii_uppercase() {
                c @ ('A'..='Z' | '0'..='9') => Self::Char(c),
                c @ ('-' | '=' | '/' | '\\' | '[' | ']' | ',' | '.' | ';' | '\'' | '`') => {
                    Self::Char(c)
                }
                _ => return None,
            },
            Key::F(n @ 1..=24) => Self::F(n),
            Key::F(_) => return None,
            Key::Up => Self::Up,
            Key::Down => Self::Down,
            Key::Left => Self::Left,
            Key::Right => Self::Right,
            Key::Home => Self::Home,
            Key::End => Self::End,
            Key::PageUp => Self::PageUp,
            Key::PageDown => Self::PageDown,
            Key::Tab => Self::Tab,
            Key::Enter => Self::Enter,
            Key::Escape => Self::Escape,
            Key::Backspace => Self::Backspace,
            Key::Delete => Self::Delete,
            Key::Insert => Self::Insert,
        })
    }

    /// The terminal input key it is. A letter is the lower case one the keyboard sends.
    #[must_use]
    pub fn to_input(self) -> Key {
        match self {
            Self::Char(c) => Key::Char(c.to_ascii_lowercase()),
            Self::Space => Key::Char(' '),
            Self::F(n) => Key::F(n),
            Self::Up => Key::Up,
            Self::Down => Key::Down,
            Self::Left => Key::Left,
            Self::Right => Key::Right,
            Self::Home => Key::Home,
            Self::End => Key::End,
            Self::PageUp => Key::PageUp,
            Self::PageDown => Key::PageDown,
            Self::Tab => Key::Tab,
            Self::Enter => Key::Enter,
            Self::Escape => Key::Escape,
            Self::Backspace => Key::Backspace,
            Self::Delete => Key::Delete,
            Self::Insert => Key::Insert,
        }
    }
}

impl fmt::Display for ShortcutKey {
    /// The name a menu writes: `T`, `1`, `F5`, `PgUp`, `Del`, `Esc`, `=`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(c) => write!(f, "{c}"),
            Self::F(n) => write!(f, "F{n}"),
            Self::Up => f.write_str("Up"),
            Self::Down => f.write_str("Down"),
            Self::Left => f.write_str("Left"),
            Self::Right => f.write_str("Right"),
            Self::Home => f.write_str("Home"),
            Self::End => f.write_str("End"),
            Self::PageUp => f.write_str("PgUp"),
            Self::PageDown => f.write_str("PgDn"),
            Self::Tab => f.write_str("Tab"),
            Self::Enter => f.write_str("Enter"),
            Self::Escape => f.write_str("Esc"),
            Self::Backspace => f.write_str("Backspace"),
            Self::Delete => f.write_str("Del"),
            Self::Insert => f.write_str("Insert"),
            Self::Space => f.write_str("Space"),
        }
    }
}

/// A key press as a command is matched against it: a key and what is held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: ShortcutKey,
    pub modifiers: Modifiers,
}

impl KeyPress {
    #[must_use]
    pub fn new(key: ShortcutKey, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    /// A press of a terminal input key, `None` for a key no shortcut can name.
    #[must_use]
    pub fn from_input(key: Key, modifiers: Modifiers) -> Option<Self> {
        Some(Self::new(ShortcutKey::from_input(key)?, modifiers))
    }
}

// ----- Shortcuts -------------------------------------------------------------------------------------------------------

/// Keys as a keys file writes them, `Ctrl+Shift+T`, read into the key and what is held with it and written back the
/// same way whatever way they were written: `Ctrl`, `Shift` and `Alt` in any order and the key last, a letter, a
/// digit, `F1` to `F12`, the arrows by name, `PgUp` and `PgDn`, `Home`, `End`, `Tab`, `Enter`, `Esc`, `Del`, and the
/// punctuation as itself. `Control`, `Cmd` and `Command` are `Ctrl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub key: ShortcutKey,
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Shortcut {
    /// The key and what is held with it, `None` for a text that isn't one.
    ///
    /// A plus at the very end of the text is the key itself (`Ctrl+Shift++`, the `=` key with Shift), which splitting on
    /// `+` would lose. A bare `+` is not a shortcut, as in C#.
    #[must_use]
    pub fn parse(written: &str) -> Option<Self> {
        let (head, plus_is_key) = match written.strip_suffix("++") {
            Some(head) => (head, true),
            None => (written, false),
        };
        let (mut control, mut shift, mut alt) = (false, false, false);
        let mut key = None;
        let parts = head
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .chain(plus_is_key.then_some("="));
        for part in parts {
            if part.eq_ignore_ascii_case("ctrl")
                || part.eq_ignore_ascii_case("control")
                || part.eq_ignore_ascii_case("cmd")
                || part.eq_ignore_ascii_case("command")
            {
                control = true;
            } else if part.eq_ignore_ascii_case("shift") {
                shift = true;
            } else if part.eq_ignore_ascii_case("alt") {
                alt = true;
            } else {
                if key.is_some() {
                    return None;
                }
                key = Some(ShortcutKey::from_name(part)?);
            }
        }
        Some(Self {
            key: key?,
            control,
            shift,
            alt,
        })
    }

    /// Whether a press is this key, held exactly so.
    ///
    /// Ctrl in a shortcut is Command on a Mac (`primary_is_command`), where Control itself is the shell's (Control C,
    /// Control R), so a press with Control held is never one of the terminal's shortcuts there.
    #[must_use]
    pub fn matches(&self, press: KeyPress, primary_is_command: bool) -> bool {
        let held = press.modifiers;
        let primary = if primary_is_command {
            held.contains(Modifiers::SUPER)
        } else {
            held.contains(Modifiers::CONTROL)
        };
        press.key == self.key
            && primary == self.control
            && (!primary_is_command || !held.contains(Modifiers::CONTROL))
            && held.contains(Modifiers::SHIFT) == self.shift
            && held.contains(Modifiers::ALT) == self.alt
    }

    /// The text as the menus would write it, `None` for one that isn't a key.
    #[must_use]
    pub fn tidy(written: &str) -> Option<String> {
        Self::parse(written).map(|shortcut| shortcut.to_string())
    }

    /// Every name a key can be written with, for completing one in an editor.
    pub fn key_names() -> impl Iterator<Item = String> {
        NAMED
            .iter()
            .map(|(written, _)| (*written).to_owned())
            .chain(('A'..='Z').map(String::from))
            .chain(('0'..='9').map(String::from))
            .chain((1..=12).map(|n| format!("F{n}")))
            .chain(WORDS.iter().map(|(written, _)| (*written).to_owned()))
    }
}

impl fmt::Display for Shortcut {
    /// The way the menus write a key: control first, then shift, then alt.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.control {
            f.write_str("Ctrl+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        write!(f, "{}", self.key)
    }
}

// ----- Commands --------------------------------------------------------------------------------------------------------

/// Whoever registered a command (an extension), by an identity the registrar makes up and keeps, the C# owner object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommandOwner(pub u64);

/// Something a terminal application can do, by name.
pub struct TerminalCommand {
    name: String,
    title: String,
    run: Box<dyn FnMut()>,
    owner: Option<CommandOwner>,
    key: String,
    shortcut: Option<Shortcut>,
}

impl fmt::Debug for TerminalCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalCommand")
            .field("name", &self.name)
            .field("title", &self.title)
            .field("owner", &self.owner)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl TerminalCommand {
    /// The stable id.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What the palette and the menus call it.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    /// Does what it does.
    pub fn run(&mut self) {
        (self.run)();
    }

    pub fn set_run(&mut self, run: impl FnMut() + 'static) {
        self.run = Box::new(run);
    }

    #[must_use]
    pub fn owner(&self) -> Option<CommandOwner> {
        self.owner
    }

    /// The key as the menus write it, empty for none.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The key read, `None` for none.
    #[must_use]
    pub fn shortcut(&self) -> Option<Shortcut> {
        self.shortcut
    }

    /// Puts it on a key, empty for none. `false` for a text that isn't a key, which leaves it where it was.
    pub fn bind(&mut self, key: &str) -> bool {
        if key.is_empty() {
            self.key.clear();
            self.shortcut = None;
            return true;
        }
        let Some(shortcut) = Shortcut::parse(key) else {
            return false;
        };
        self.key = shortcut.to_string();
        self.shortcut = Some(shortcut);
        true
    }
}

/// The commands of a terminal application, by name, in the order they were registered, each on the key its keys
/// files say or the one it asked for.
pub struct TerminalCommands {
    commands: Vec<TerminalCommand>,
    /// What the keys files say, a command's name and its key, in the order a name was first said; a later file's
    /// word for a name replaces the earlier one in place.
    bound: Vec<(String, String)>,
    primary_is_command: bool,
    generation: u64,
    problems: Vec<String>,
    on_problem: Option<Box<dyn FnMut(&str)>>,
    on_changed: Option<Box<dyn FnMut()>>,
}

impl Default for TerminalCommands {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            bound: Vec::new(),
            primary_is_command: cfg!(target_os = "macos"),
            generation: 0,
            problems: Vec::new(),
            on_problem: None,
            on_changed: None,
        }
    }
}

impl fmt::Debug for TerminalCommands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalCommands")
            .field("commands", &self.commands)
            .field("bound", &self.bound)
            .field("primary_is_command", &self.primary_is_command)
            .finish_non_exhaustive()
    }
}

/// A keys file the text of which is not one, or which can't be read here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeysError(pub String);

impl fmt::Display for KeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeysError {}

impl TerminalCommands {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry for the platform it says (a Mac, where Ctrl in a shortcut is Command), for tests and for a host that
    /// knows better than the build target.
    #[must_use]
    pub fn with_primary_is_command(primary_is_command: bool) -> Self {
        Self {
            primary_is_command,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn primary_is_command(&self) -> bool {
        self.primary_is_command
    }

    pub fn set_primary_is_command(&mut self, primary_is_command: bool) {
        self.primary_is_command = primary_is_command;
    }

    /// Every command, in the order they were registered, which is the order a palette lists them in.
    #[must_use]
    pub fn all(&self) -> &[TerminalCommand] {
        &self.commands
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.commands.len()
    }

    /// Counts what changed: a command came or went or moved key. For menus that write the keys, and for anything that
    /// would rather ask than be called.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Called with what went wrong reading a keys file or binding a key, as it happens.
    pub fn set_on_problem(&mut self, on_problem: impl FnMut(&str) + 'static) {
        self.on_problem = Some(Box::new(on_problem));
    }

    /// Called when a command came or went or moved key.
    pub fn set_on_changed(&mut self, on_changed: impl FnMut() + 'static) {
        self.on_changed = Some(Box::new(on_changed));
    }

    /// What has gone wrong since this was last asked, oldest first.
    pub fn take_problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.problems)
    }

    fn problem(&mut self, message: String) {
        if let Some(on_problem) = &mut self.on_problem {
            on_problem(&message);
        }
        self.problems.push(message);
    }

    fn changed(&mut self) {
        self.generation += 1;
        if let Some(on_changed) = &mut self.on_changed {
            on_changed();
        }
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.commands
            .iter()
            .position(|command| command.name.eq_ignore_ascii_case(name))
    }

    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.position(name).is_some()
    }

    #[must_use]
    pub fn find(&self, name: &str) -> Option<&TerminalCommand> {
        self.position(name).map(|at| &self.commands[at])
    }

    pub fn find_mut(&mut self, name: &str) -> Option<&mut TerminalCommand> {
        let at = self.position(name)?;
        Some(&mut self.commands[at])
    }

    /// The key a command is on as the menus write it, empty for none or no such command.
    #[must_use]
    pub fn key_of(&self, name: &str) -> &str {
        self.find(name).map_or("", TerminalCommand::key)
    }

    /// Puts a command in, over one of the same name (which goes, and this one is last), on the key the keys files say
    /// or the one it asks for (empty for none). A key that isn't one is said as a problem and leaves it on none.
    pub fn register(
        &mut self,
        name: impl Into<String>,
        title: impl Into<String>,
        run: impl FnMut() + 'static,
        key: &str,
        owner: Option<CommandOwner>,
    ) -> &TerminalCommand {
        let name = name.into();
        if let Some(old) = self.position(&name) {
            self.commands.remove(old);
        }
        let mut command = TerminalCommand {
            name,
            title: title.into(),
            run: Box::new(run),
            owner,
            key: String::new(),
            shortcut: None,
        };
        let wanted = self
            .bound_key(&command.name)
            .map_or_else(|| key.to_owned(), str::to_owned);
        if !command.bind(&wanted) {
            let message = format!(
                "{}: no key called {wanted}, they're written like Ctrl+Shift+K",
                command.name
            );
            self.problem(message);
        }
        self.commands.push(command);
        self.changed();
        &self.commands[self.commands.len() - 1]
    }

    /// Takes out every command an owner registered, an extension switched off or gone wrong.
    pub fn unregister(&mut self, owner: CommandOwner) {
        let before = self.commands.len();
        self.commands.retain(|command| command.owner != Some(owner));
        if self.commands.len() != before {
            self.changed();
        }
    }

    /// Takes out one command by name.
    pub fn remove(&mut self, name: &str) -> bool {
        let Some(at) = self.position(name) else {
            return false;
        };
        self.commands.remove(at);
        self.changed();
        true
    }

    /// The command a press is, in the order they were registered, `None` for a press no command is on. Allocates
    /// nothing: it is asked every key.
    #[must_use]
    pub fn match_press(&self, press: KeyPress) -> Option<&TerminalCommand> {
        self.commands.iter().find(|command| {
            command
                .shortcut
                .is_some_and(|key| key.matches(press, self.primary_is_command))
        })
    }

    /// Runs the command a press is and says its name, `None` (and nothing runs) for a press no command is on.
    pub fn dispatch(&mut self, press: KeyPress) -> Option<&str> {
        let primary_is_command = self.primary_is_command;
        let at = self.commands.iter().position(|command| {
            command
                .shortcut
                .is_some_and(|key| key.matches(press, primary_is_command))
        })?;
        self.commands[at].run();
        Some(&self.commands[at].name)
    }

    /// Runs a command by name, `false` when there is none.
    pub fn run(&mut self, name: &str) -> bool {
        match self.find_mut(name) {
            Some(command) => {
                command.run();
                true
            }
            None => false,
        }
    }

    // ----- Keys files ---------------------------------------------------------------------------------------------------

    /// What the keys files read so far say of a command, `None` for a command no file names. The key is as the file
    /// wrote it (it may be empty, which puts the command on no key).
    #[must_use]
    pub fn bound_key(&self, name: &str) -> Option<&str> {
        self.bound
            .iter()
            .find(|(bound, _)| bound.eq_ignore_ascii_case(name))
            .map(|(_, key)| key.as_str())
    }

    /// Everything the keys files read so far say, a name and a key each, in the order a name was first said.
    #[must_use]
    pub fn bound(&self) -> &[(String, String)] {
        &self.bound
    }

    fn bind_from_file(&mut self, name: &str, key: &str) {
        match self
            .bound
            .iter_mut()
            .find(|(bound, _)| bound.eq_ignore_ascii_case(name))
        {
            Some(entry) => entry.1 = key.to_owned(),
            None => self.bound.push((name.to_owned(), key.to_owned())),
        }
    }

    /// Reads keys files given as text, each over the ones before it, and puts every command there is on what they say.
    /// A layer is a name for saying where a mistake is (the file name) and the text of the file, `None` for one that
    /// isn't there, which is skipped; one that doesn't read is said and skipped. What an earlier call read is
    /// forgotten: the layers are all of them.
    ///
    /// A command a file doesn't name keeps the key it has. One a file names that does not say a key is said as a
    /// problem against the last layer, as C# does, and stays where it was.
    pub fn load_keys_texts<'a>(
        &mut self,
        layers: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    ) {
        self.bound.clear();
        let mut last = "keys.hor";
        for (label, text) in layers {
            last = label;
            let Some(text) = text else { continue };
            let (read, wrong) = Self::read_some_keys_text(text);
            if let Some(error) = wrong {
                self.problem(match read.is_empty() {
                    true => format!("{label} didn't read, {error}"),
                    false => format!("{label}: {error}. Everything else in it counts"),
                });
            }
            for (name, key) in read {
                self.bind_from_file(&name, &key);
            }
        }
        let wanted: Vec<(usize, String)> = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(at, command)| {
                self.bound_key(&command.name)
                    .map(|key| (at, key.to_owned()))
            })
            .collect();
        for (at, key) in wanted {
            if !self.commands[at].bind(&key) {
                let message = format!("{last}: no key called {key} for {}", self.commands[at].name);
                self.problem(message);
            }
        }
        self.changed();
    }

    /// [`load_keys_texts`](Self::load_keys_texts) for files on disk, which the caller names. A path that is not a file is
    /// skipped; one that can't be read is said and skipped.
    pub fn load_keys<P: AsRef<std::path::Path>>(&mut self, files: &[P]) {
        let mut texts: Vec<(String, Option<String>)> = Vec::with_capacity(files.len());
        let mut unreadable = Vec::new();
        for file in files {
            let path = file.as_ref();
            let label = path
                .file_name()
                .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
            if !path.is_file() {
                texts.push((label, None));
                continue;
            }
            match std::fs::read(path) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(text) => texts.push((label, Some(text))),
                    Err(_) => {
                        unreadable.push(format!("{label} didn't read, it is not UTF-8 text"));
                        texts.push((label, None));
                    }
                },
                Err(error) => {
                    unreadable.push(format!("{label} didn't read, {error}"));
                    texts.push((label, None));
                }
            }
        }
        for message in unreadable {
            self.problem(message);
        }
        self.load_keys_texts(
            texts
                .iter()
                .map(|(label, text)| (label.as_str(), text.as_deref())),
        );
    }

    /// What a keys file says, a command name and its key in the order written, nothing for a value that is not a
    /// text.
    ///
    /// The file is data, `let keys = { … };`, and nothing in it runs. It may begin with `#define dusk`, as the files do
    /// that Hex wrote.
    ///
    /// # Errors
    /// The first thing in it that isn't data, with its line, or that it declares no object called `keys`.
    #[cfg(feature = "hidl")]
    pub fn read_keys_text(text: &str) -> Result<Vec<(String, String)>, KeysError> {
        match Self::read_some_keys_text(text) {
            (_, Some(wrong)) => Err(wrong),
            (keys, None) => Ok(keys),
        }
    }

    /// [`read_keys_text`](Self::read_keys_text) for a file that may have a mistake: what can be read of it, and the first
    /// mistake. One entry that isn't right costs no other key.
    #[cfg(feature = "hidl")]
    pub fn read_some_keys_text(text: &str) -> (Vec<(String, String)>, Option<KeysError>) {
        use horizon_hidl::{Value, read_some_declarations};

        let (declared, wrong) = read_some_declarations("keys", text);
        let wrong = wrong
            .map(|wrong| KeysError(format!("{} (line {}, column {})", wrong.message, wrong.line, wrong.column)));
        let Some(Value::Object(keys)) =
            declared.into_iter().find(|(name, _)| name == "keys").map(|(_, value)| value)
        else {
            let none = || KeysError("it has to declare an object called 'keys'".to_owned());
            return (Vec::new(), Some(wrong.unwrap_or_else(none)));
        };
        let texts = keys.into_iter().filter_map(|(name, key)| match key {
            Value::String(written) => Some((name, written)),
            _ => None,
        });
        (texts.collect(), wrong)
    }

    #[cfg(not(feature = "hidl"))]
    pub fn read_some_keys_text(text: &str) -> (Vec<(String, String)>, Option<KeysError>) {
        (Vec::new(), Self::read_keys_text(text).err())
    }

    #[cfg(not(feature = "hidl"))]
    pub fn read_keys_text(_text: &str) -> Result<Vec<(String, String)>, KeysError> {
        Err(KeysError(
            "keys files are HIDL, and this build has no HIDL (the `hidl` feature)".to_owned(),
        ))
    }

    /// A keys file of the keys given, in the order given, under a comment of `about`, for whoever writes one out.
    #[cfg(feature = "hidl")]
    pub fn write_keys<'a>(
        keys: impl IntoIterator<Item = (&'a str, &'a str)>,
        about: &str,
    ) -> Result<String, KeysError> {
        use horizon_hidl::{HidlDocument, HidlObject};

        let mut written = HidlObject::new();
        for (name, key) in keys {
            written = written.add(name, key);
        }
        HidlDocument::new()
            .comment(about.trim_end())
            .declare("keys", written, None)
            .write()
            .map_err(|error| KeysError(error.to_string()))
    }

    #[cfg(not(feature = "hidl"))]
    pub fn write_keys<'a>(
        _keys: impl IntoIterator<Item = (&'a str, &'a str)>,
        _about: &str,
    ) -> Result<String, KeysError> {
        Err(KeysError(
            "keys files are HIDL, and this build has no HIDL (the `hidl` feature)".to_owned(),
        ))
    }

    /// A keys file of every command's key as it is now, in the order they were registered (the order a palette lists
    /// them), commands with no key written as empty. Reading it back with [`load_keys_texts`](Self::load_keys_texts)
    /// puts every command where it is.
    pub fn export_keys(&self, about: &str) -> Result<String, KeysError> {
        Self::write_keys(
            self.commands
                .iter()
                .map(|command| (command.name.as_str(), command.key.as_str())),
            about,
        )
    }
}
