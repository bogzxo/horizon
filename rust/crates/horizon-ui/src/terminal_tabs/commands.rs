//! The commands of the terminals and the keys they are on.

use std::path::PathBuf;

use horizon_input::{Key, Modifiers};
use horizon_terminal::commands::{KeyPress, TerminalCommands};
use horizon_terminal::sessions::SessionPane;
use horizon_terminal::split_tree::{SplitDirection, SplitOrientation};

use super::events::TerminalEvent;
use super::tab::TerminalTab;
use super::{MOST_RECENT_COMMANDS, TerminalTabs, keys};
use crate::terminal_widget::{Closed, TerminalWidget};

impl TerminalTabs {
    /// The commands and the keys they are on.
    #[must_use]
    pub fn commands(&self) -> &TerminalCommands {
        &self.commands
    }

    /// To register further commands of the program. Their keys count while the terminal has the keyboard, and one that is
    /// pressed comes back as [`TerminalEvent::CommandTriggered`]. [`reload_keys`](Self::reload_keys) puts the keys of the files
    /// over them.
    pub fn commands_mut(&mut self) -> &mut TerminalCommands {
        &mut self.commands
    }

    /// The `keys.hor` files that go over the usual keys, the user's last, and reads them. One that isn't there is left out, and
    /// what is wrong in one is said with [`TerminalEvent::StatusMessage`].
    pub fn set_keys_files(&mut self, files: Vec<PathBuf>) {
        self.keys_files = files;
        self.reload_keys();
    }

    /// The files whose keys go over the usual ones.
    #[must_use]
    pub fn keys_files(&self) -> &[PathBuf] {
        &self.keys_files
    }

    /// Reads the usual keys and those of the files again.
    pub fn reload_keys(&mut self) {
        let problems = load_key_layers(&mut self.commands, &self.keys_files);
        for text in problems {
            self.events
                .borrow_mut()
                .push(TerminalEvent::StatusMessage { text, error: true });
        }
    }

    /// The key a terminal command is on, written like `Ctrl+Shift+T`, `""` for none.
    #[must_use]
    pub fn key_of(&self, name: &str) -> &str {
        self.commands.key_of(name)
    }

    /// The command that a key is on. The shell never gets such a key.
    pub fn match_shortcut(&self, key: Key, mods: Modifiers) -> Option<String> {
        let term_key = to_terminal_key(key)?;
        let term_mods = to_terminal_mods(mods);
        let press = KeyPress::from_input(term_key, term_mods)?;
        if belongs_to_the_program(key, mods) && self.program_has_the_screen() {
            return None;
        }
        let command = self.commands.match_press(press)?;
        Some(command.name().to_owned())
    }

    /// Whether a program such as an editor or a pager has the screen of the pane in front.
    fn program_has_the_screen(&self) -> bool {
        let pane = self.active_tab().and_then(TerminalTab::active_pane);
        pane.is_some_and(|pane| pane.source().modes().alternate_screen)
    }

    /// The terminal's own commands as `(name, "title   key")`, for a list of them.
    #[must_use]
    pub fn command_entries(&self) -> Vec<(String, String)> {
        self.commands
            .all()
            .iter()
            .filter(|c| c.name() != "ask_rename" && keys::COMMANDS.iter().any(|(name, _)| *name == c.name()))
            .map(|c| {
                let key = c.key();
                let label = if key.is_empty() {
                    c.title().to_owned()
                } else {
                    format!("{}   {key}", c.title())
                };
                (c.name().to_owned(), label)
            })
            .collect()
    }

    /// What was run in the terminals that are open, each line once, newest first and the one with the keyboard before
    /// the others. The shells say it (`shell_integration`), nothing is kept of it.
    pub fn recent_commands(&self) -> Vec<String> {
        let active = self.active_tab();
        let tabs = active
            .into_iter()
            .chain(self.tabs.iter().filter(|tab| Some(tab.id) != active.map(|tab| tab.id)));
        let panes = tabs.flat_map(|tab| tab.splits.panes().into_iter().filter_map(|id| tab.splits.pane(id)));
        let mut panes: Vec<&TerminalWidget> = panes.collect();
        if let Some(front) = self
            .active_pane()
            .and_then(|front| panes.iter().position(|pane| std::ptr::eq(*pane, front)))
        {
            panes[..=front].rotate_right(1);
        }
        let mut seen = std::collections::HashSet::new();
        let lines = panes.into_iter().flat_map(|pane| {
            let blocks = pane.blocks().into_iter().rev();
            blocks
                .map(|block| pane.command_of(&block).trim().to_owned())
                .collect::<Vec<_>>()
        });
        lines
            .filter(|line| !line.is_empty() && seen.insert(line.clone()))
            .take(MOST_RECENT_COMMANDS)
            .collect()
    }

    /// Runs a command by its name in `keys.hor`. One that the program has to do, such as asking for a name, comes back as a
    /// [`TerminalEvent`]. `false` when there was nothing to do.
    pub fn run_command(&mut self, name: &str) -> bool {
        match name {
            "new_tab" => {
                self.open_default_tab(None, None, false);
                true
            }
            "new_tab_with" => self.say(TerminalEvent::ChooseShellRequested),
            "close_tab" | "close_whole_tab" => self.close_active_tab(),
            "close_pane" => self.close_active_pane() != Closed::Nothing,
            "split_right" => self.split_active(SplitOrientation::Horizontal).is_some(),
            "split_down" => self.split_active(SplitOrientation::Vertical).is_some(),
            "focus_left" => self.focus_pane_direction(SplitDirection::Left),
            "focus_right" => self.focus_pane_direction(SplitDirection::Right),
            "focus_up" => self.focus_pane_direction(SplitDirection::Up),
            "focus_down" => self.focus_pane_direction(SplitDirection::Down),
            "swap_pane_left" => self.swap_pane_direction(SplitDirection::Left),
            "swap_pane_right" => self.swap_pane_direction(SplitDirection::Right),
            "swap_pane_up" => self.swap_pane_direction(SplitDirection::Up),
            "swap_pane_down" => self.swap_pane_direction(SplitDirection::Down),
            "scroll_top" => {
                self.scroll_to_top();
                true
            }
            "scroll_bottom" => {
                self.scroll_to_bottom();
                true
            }
            "clear" => self.clear_active(),
            "copy" => self.copy_selection().is_some(),
            "select_all" => self.select_all(),
            "find" => {
                self.begin_find();
                true
            }
            "find_next" => self.find_next(1),
            "find_previous" => self.find_next(-1),
            "find_clear" => {
                self.close_find();
                true
            }
            "toggle_zoom" | "zoom_pane" => {
                self.toggle_zoom();
                true
            }
            "next_tab" => self.next_tab(),
            "prev_tab" | "previous_tab" => self.prev_tab(),
            "tab_1" => self.select_tab_index(0),
            "tab_2" => self.select_tab_index(1),
            "tab_3" => self.select_tab_index(2),
            "tab_4" => self.select_tab_index(3),
            "tab_5" => self.select_tab_index(4),
            "move_tab_left" => self.active_tab.is_some_and(|id| self.move_tab(id, -1)),
            "move_tab_right" => self.active_tab.is_some_and(|id| self.move_tab(id, 1)),
            "rename_tab" | "ask_rename" => match self.active_tab() {
                Some(tab) => {
                    let event = TerminalEvent::RenameRequested {
                        tab: tab.id,
                        current: tab.title(),
                    };
                    self.say(event)
                }
                None => false,
            },
            "rename_pane" => match (self.active_tab, self.active_pane()) {
                (Some(tab), Some(pane)) => {
                    let current = pane.pane_name().unwrap_or_default().to_owned();
                    self.say(TerminalEvent::RenamePaneRequested { tab, current })
                }
                _ => false,
            },
            "previous_command" | "jump_previous_command" => self.jump_to_command(-1),
            "next_command" | "jump_next_command" => self.jump_to_command(1),
            "select_output" => self.select_last_output(),
            "copy_output" => self.copy_last_output(),
            "rerun" => self.rerun_last_command(),
            "rerun_on_save" => self.active_tab.is_some_and(|tab| self.toggle_on_save(tab).is_some()),
            "first_error" => match self.active_tab.and_then(|tab| self.first_error(tab)) {
                Some((path, line, column)) => self.say(TerminalEvent::BlockOpen { path, line, column }),
                None => false,
            },
            "list_commands" | "keys" => {
                let entries = self.command_entries();
                self.say(TerminalEvent::CommandListRequested { entries })
            }
            "history_search" => {
                let lines = self.recent_commands();
                self.say(TerminalEvent::HistorySearchRequested { lines })
            }
            "zoom_in" => self.say(TerminalEvent::ZoomRequested { steps: 1.0 }),
            "zoom_out" => self.say(TerminalEvent::ZoomRequested { steps: -1.0 }),
            "zoom_reset" => self.say(TerminalEvent::ZoomRequested { steps: 0.0 }),
            "open_keys" => self.say(TerminalEvent::OpenKeysRequested),
            "palette" => self.say(TerminalEvent::PaletteRequested),
            "open_settings" => self.say(TerminalEvent::SettingsRequested),
            other if self.commands.contains(other) => self.say(TerminalEvent::CommandTriggered { name: other.to_owned() }),
            _ => false,
        }
    }
}

/// Puts the usual keys and then those of `files` on the commands, and says what is wrong in them.
pub(super) fn load_key_layers(commands: &mut TerminalCommands, files: &[PathBuf]) -> Vec<String> {
    let texts: Vec<(String, Option<String>)> = files
        .iter()
        .map(|path| {
            // With its folder, since there can be several files of this name.
            let name = path
                .parent()
                .and_then(|folder| path.strip_prefix(folder.parent()?).ok())
                .unwrap_or(path);
            (name.display().to_string(), std::fs::read_to_string(path).ok())
        })
        .collect();
    let mac = cfg!(target_os = "macos").then_some(keys::MAC_KEYS_HOR);
    let layers = [("keys.hor", Some(keys::DEFAULT_KEYS_HOR)), ("keys.hor", mac)];
    let layers = layers
        .into_iter()
        .chain(texts.iter().map(|(label, text)| (label.as_str(), text.as_deref())));
    commands.load_keys_texts(layers);
    commands.take_problems()
}

/// Whether a full screen program expects a key the terminal has a shortcut on: Control and a letter or
/// an arrow. With Shift or Command, and for changing tabs, the terminal keeps it.
fn belongs_to_the_program(key: Key, held: Modifiers) -> bool {
    held.control && !held.shift && !held.alt && !held.super_key && key != Key::Tab
}

fn to_terminal_mods(mods: Modifiers) -> horizon_terminal::Modifiers {
    let mut out = horizon_terminal::Modifiers::NONE;
    if mods.shift {
        out = out.union(horizon_terminal::Modifiers::SHIFT);
    }
    if mods.alt {
        out = out.union(horizon_terminal::Modifiers::ALT);
    }
    if mods.control {
        out = out.union(horizon_terminal::Modifiers::CONTROL);
    }
    if mods.super_key {
        out = out.union(horizon_terminal::Modifiers::SUPER);
    }
    out
}

fn to_terminal_key(key: Key) -> Option<horizon_terminal::Key> {
    use horizon_terminal::Key as TK;
    Some(match key {
        Key::Up => TK::Up,
        Key::Down => TK::Down,
        Key::Left => TK::Left,
        Key::Right => TK::Right,
        Key::Home => TK::Home,
        Key::End => TK::End,
        Key::PageUp => TK::PageUp,
        Key::PageDown => TK::PageDown,
        Key::Insert => TK::Insert,
        Key::Delete => TK::Delete,
        Key::Backspace => TK::Backspace,
        Key::Tab => TK::Tab,
        Key::Enter | Key::KeypadEnter => TK::Enter,
        Key::Escape => TK::Escape,
        Key::Space => TK::Char(' '),
        Key::Apostrophe => TK::Char('\''),
        Key::Comma => TK::Char(','),
        Key::Minus => TK::Char('-'),
        Key::Period => TK::Char('.'),
        Key::Slash => TK::Char('/'),
        Key::Semicolon => TK::Char(';'),
        Key::Equal => TK::Char('='),
        Key::LeftBracket => TK::Char('['),
        Key::BackSlash => TK::Char('\\'),
        Key::RightBracket => TK::Char(']'),
        Key::GraveAccent => TK::Char('`'),
        Key::Number0 => TK::Char('0'),
        Key::Number1 => TK::Char('1'),
        Key::Number2 => TK::Char('2'),
        Key::Number3 => TK::Char('3'),
        Key::Number4 => TK::Char('4'),
        Key::Number5 => TK::Char('5'),
        Key::Number6 => TK::Char('6'),
        Key::Number7 => TK::Char('7'),
        Key::Number8 => TK::Char('8'),
        Key::Number9 => TK::Char('9'),
        Key::A => TK::Char('a'),
        Key::B => TK::Char('b'),
        Key::C => TK::Char('c'),
        Key::D => TK::Char('d'),
        Key::E => TK::Char('e'),
        Key::F => TK::Char('f'),
        Key::G => TK::Char('g'),
        Key::H => TK::Char('h'),
        Key::I => TK::Char('i'),
        Key::J => TK::Char('j'),
        Key::K => TK::Char('k'),
        Key::L => TK::Char('l'),
        Key::M => TK::Char('m'),
        Key::N => TK::Char('n'),
        Key::O => TK::Char('o'),
        Key::P => TK::Char('p'),
        Key::Q => TK::Char('q'),
        Key::R => TK::Char('r'),
        Key::S => TK::Char('s'),
        Key::T => TK::Char('t'),
        Key::U => TK::Char('u'),
        Key::V => TK::Char('v'),
        Key::W => TK::Char('w'),
        Key::X => TK::Char('x'),
        Key::Y => TK::Char('y'),
        Key::Z => TK::Char('z'),
        Key::F1 => TK::F(1),
        Key::F2 => TK::F(2),
        Key::F3 => TK::F(3),
        Key::F4 => TK::F(4),
        Key::F5 => TK::F(5),
        Key::F6 => TK::F(6),
        Key::F7 => TK::F(7),
        Key::F8 => TK::F(8),
        Key::F9 => TK::F(9),
        Key::F10 => TK::F(10),
        Key::F11 => TK::F(11),
        Key::F12 => TK::F(12),
        Key::F13 => TK::F(13),
        Key::F14 => TK::F(14),
        Key::F15 => TK::F(15),
        Key::F16 => TK::F(16),
        Key::F17 => TK::F(17),
        Key::F18 => TK::F(18),
        Key::F19 => TK::F(19),
        Key::F20 => TK::F(20),
        Key::F21 => TK::F(21),
        Key::F22 => TK::F(22),
        Key::F23 => TK::F(23),
        Key::F24 => TK::F(24),
        _ => return None,
    })
}
