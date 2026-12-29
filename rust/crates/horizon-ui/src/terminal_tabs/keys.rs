//! The names of the commands and the keys they are on as long as no `keys.hor` says otherwise.

use horizon_terminal::commands::TerminalCommands;

/// The usual keys.
pub(super) const DEFAULT_KEYS_HOR: &str = r#"// Default key bindings of the terminal
let keys = {
    new_tab: "Ctrl+Shift+T",
    new_tab_with: "Ctrl+Shift+N",
    close_tab: "Ctrl+Shift+W",
    close_whole_tab: "",
    next_tab: "Ctrl+Tab",
    previous_tab: "Ctrl+Shift+Tab",
    rename_tab: "Ctrl+Shift+R",
    tab_1: "Ctrl+Alt+1",
    tab_2: "Ctrl+Alt+2",
    tab_3: "Ctrl+Alt+3",
    tab_4: "Ctrl+Alt+4",
    tab_5: "Ctrl+Alt+5",

    split_right: "Ctrl+Shift+D",
    split_down: "Ctrl+Shift+E",
    close_pane: "Ctrl+Shift+Q",
    zoom_pane: "Ctrl+Shift+Z",
    move_tab_left: "Ctrl+Shift+PgUp",
    move_tab_right: "Ctrl+Shift+PgDn",
    swap_pane_left: "Ctrl+Alt+Shift+Left",
    swap_pane_right: "Ctrl+Alt+Shift+Right",
    swap_pane_up: "Ctrl+Alt+Shift+Up",
    swap_pane_down: "Ctrl+Alt+Shift+Down",
    rename_pane: "",
    focus_left: "Ctrl+Shift+Left",
    focus_right: "Ctrl+Shift+Right",
    focus_up: "Ctrl+Shift+Up",
    focus_down: "Ctrl+Shift+Down",

    previous_command: "Ctrl+Up",
    next_command: "Ctrl+Down",
    select_output: "Ctrl+Shift+A",
    copy_output: "",
    rerun: "",
    rerun_on_save: "",
    first_error: "",
    list_commands: "Ctrl+Shift+L",
    scroll_top: "Ctrl+Shift+Home",
    scroll_bottom: "Ctrl+Shift+End",
    find: "Ctrl+F",
    find_next: "F3",
    find_previous: "Shift+F3",
    history_search: "",

    palette: "",
    copy: "Ctrl+Shift+C",
    clear: "",
    zoom_in: "Ctrl+Shift+=",
    zoom_out: "Ctrl+Shift+-",
    zoom_reset: "Ctrl+Shift+0",
    keys: "Ctrl+Shift+K",
    open_settings: "Ctrl+Shift+,",
    open_keys: ""
};
"#;

/// Over the default keys on macOS, where Ctrl is written for Command and the shell has Control. Command, Shift and Q
/// logs the user out there.
pub(super) const MAC_KEYS_HOR: &str = "let keys = {\n    clear: \"Ctrl+K\",\n    close_pane: \"Ctrl+W\"\n};\n";

/// Every command with its title.
pub(super) const COMMANDS: &[(&str, &str)] = &[
    ("new_tab", "New Tab"),
    ("new_tab_with", "New Tab with Shell..."),
    ("close_tab", "Close Tab"),
    ("close_whole_tab", "Close Tab"),
    ("next_tab", "Next Tab"),
    ("previous_tab", "Previous Tab"),
    ("rename_tab", "Rename Tab"),
    ("ask_rename", "Rename Tab"),
    ("tab_1", "Tab 1"),
    ("tab_2", "Tab 2"),
    ("tab_3", "Tab 3"),
    ("tab_4", "Tab 4"),
    ("tab_5", "Tab 5"),
    ("move_tab_left", "Move Tab Left"),
    ("move_tab_right", "Move Tab Right"),
    ("split_right", "Split Right"),
    ("split_down", "Split Down"),
    ("close_pane", "Close Pane"),
    ("zoom_pane", "Toggle Maximized Pane"),
    ("rename_pane", "Rename Pane"),
    ("swap_pane_left", "Swap Pane Left"),
    ("swap_pane_right", "Swap Pane Right"),
    ("swap_pane_up", "Swap Pane Up"),
    ("swap_pane_down", "Swap Pane Down"),
    ("focus_left", "Focus Left Pane"),
    ("focus_right", "Focus Right Pane"),
    ("focus_up", "Focus Pane Above"),
    ("focus_down", "Focus Pane Below"),
    ("previous_command", "Previous Command"),
    ("next_command", "Next Command"),
    ("select_output", "Select Last Output"),
    ("copy_output", "Copy Last Output"),
    ("rerun", "Rerun Last Command"),
    ("rerun_on_save", "Run last command on save"),
    ("first_error", "Go to first error of last command"),
    ("list_commands", "Show Commands"),
    ("scroll_top", "Scroll to Top"),
    ("scroll_bottom", "Scroll to Bottom"),
    ("find", "Find"),
    ("find_next", "Find Next"),
    ("find_previous", "Find Previous"),
    ("find_clear", "Clear Search"),
    ("history_search", "Run Recent Command"),
    ("palette", "Command Palette"),
    ("copy", "Copy"),
    ("clear", "Clear Screen"),
    ("zoom_in", "Increase Font Size"),
    ("zoom_out", "Decrease Font Size"),
    ("zoom_reset", "Reset Font Size"),
    ("keys", "Keyboard Shortcuts"),
    ("open_settings", "Settings"),
    ("open_keys", "Edit Keyboard Shortcuts"),
];

/// Registers all of them, on no key until a `keys.hor` says so.
pub(super) fn register_terminal_commands(commands: &mut TerminalCommands) {
    for (name, title) in COMMANDS {
        commands.register(*name, *title, || {}, "", None);
    }
}
