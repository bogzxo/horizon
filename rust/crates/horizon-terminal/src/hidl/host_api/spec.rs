//! The terminal object of a plugin as a table: every member there is, what it takes and a line of help, the same
//! words the C# host's `CoreApi` and `BlocksFunctions` have. [`TerminalApi`](crate::hidl::TerminalApi) is made from it,
//! and an editor lists it for completion.

/// A function of the terminal object as an editor describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApiFunction {
    pub name: &'static str,
    /// The parameters as the help shows them, `"name, title, func(terminal), key"`.
    pub parameters: &'static str,
    pub help: &'static str,
    /// How many arguments it takes at most.
    pub arity: usize,
}

impl ApiFunction {
    #[must_use]
    pub const fn new(name: &'static str, parameters: &'static str, help: &'static str, arity: usize) -> Self {
        Self { name, parameters, help, arity }
    }
}

/// The members of the terminal object that are text rather than functions, what this is and who is asking. The value
/// of `plugin_folder` is the plugin's, the others the host's.
pub const CONSTANTS: &[(&str, &str)] = &[
    ("plugin_folder", "The folder of the plugin that asks."),
    ("host", "Which program this is, \"dusk\" or \"hex\"."),
    ("version", "The program's version."),
    ("platform", "\"windows\", \"mac\" or \"linux\"."),
];

/// The functions every host has whatever program it is in, tabs, panes, the focused terminal, the history, profiles,
/// what the program is asked for and the settings.
pub const CORE_FUNCTIONS: &[ApiFunction] = &[
    ApiFunction::new("command", "name, title, func(terminal), key", "Registers a command, in the palette and on its key (\"Ctrl+Shift+T\", \"\" for none). keys.hor can move it.", 4),
    ApiFunction::new("run", "name", "Runs any command by name, true when there was one.", 1),
    ApiFunction::new("commands", "", "The names of every command there is.", 0),
    ApiFunction::new("key_of", "name", "The key a command is on, \"\" for none.", 1),
    ApiFunction::new("new_tab", "profile?, folder?", "Opens a tab of a profile (its id), the usual one when none is given, and says which tab it is.", 2),
    ApiFunction::new("close_tab", "index?", "Closes a tab, the open one when none is given.", 1),
    ApiFunction::new("next_tab", "", "The tab after the open one, round to the first.", 0),
    ApiFunction::new("previous_tab", "", "The tab before the open one, round to the last.", 0),
    ApiFunction::new("select_tab", "index", "Opens a tab by its place, 0 for the first.", 1),
    ApiFunction::new("rename_tab", "title", "Renames the open tab, \"\" for the title its shell gives it.", 1),
    ApiFunction::new("move_tab", "index", "Moves the open tab to another place in the strip.", 1),
    ApiFunction::new("tab", "", "Which tab is open, 0 for the first, -1 for none.", 0),
    ApiFunction::new("tabs", "", "The titles of every tab.", 0),
    ApiFunction::new("split", "\"right\" or \"down\", profile?", "Splits the focused pane, a new shell on its right or under it.", 2),
    ApiFunction::new("close_pane", "", "Closes the focused pane, a tab's last closes the tab.", 0),
    ApiFunction::new("focus", "\"left\", \"right\", \"up\" or \"down\"", "Moves the keyboard to the pane next to the focused one, true when there was one.", 1),
    ApiFunction::new("panes", "", "How many panes the open tab has.", 0),
    ApiFunction::new("zoom_pane", "", "The focused pane over the whole of its tab and back.", 0),
    ApiFunction::new("step_tab", "by", "The open tab moved along the strip by so many places, -1 a step to the left.", 1),
    ApiFunction::new("swap_pane", "direction", "The focused pane swapped with the one next to it, left, right, up or down, false when there is none.", 1),
    ApiFunction::new("rename_pane", "name?", "Renames the focused pane, asks for the name when none is given, \"\" for the program's title.", 1),
    ApiFunction::new("pane_title", "", "What the focused pane is called.", 0),
    ApiFunction::new("tui", "name, where?", "Runs a program with a screen of its own written in HIDL (files, git, processes, settings, repl, or one of the user's tui folder, or a path), in a new tab, \"split\" or \"down\".", 2),
    ApiFunction::new("tuis", "", "The names of the programs with a screen of their own there are.", 0),
    ApiFunction::new("write", "text", "Types text into the focused shell as if it was typed.", 1),
    ApiFunction::new("send", "line", "Types a line into the focused shell and presses Return.", 1),
    ApiFunction::new("feed", "text", "Writes text onto the focused terminal's screen as if its program had, colours and all.", 1),
    ApiFunction::new("screen", "", "The text on the focused terminal's screen.", 0),
    ApiFunction::new("selection", "", "What is selected in the focused terminal, \"\" for nothing.", 0),
    ApiFunction::new("copy", "", "Copies what is selected in the focused terminal.", 0),
    ApiFunction::new("title", "", "What the focused terminal's program called it.", 0),
    ApiFunction::new("columns", "", "How many columns the focused terminal has.", 0),
    ApiFunction::new("rows", "", "How many rows the focused terminal has.", 0),
    ApiFunction::new("running", "", "Whether the focused terminal's shell is still going.", 0),
    ApiFunction::new("folder", "", "The folder the focused terminal's shell is in, as far as it has said.", 0),
    ApiFunction::new("problem_matcher", "name, pattern, place?", "A way a program says what is wrong, a regex with groups file, line, column, kind and message (and a second for the place of a two line one), read off every terminal.", 3),
    ApiFunction::new("output_rule", "name, pattern, colour, underline?", "Colours what programs write where it matches a regex and they left it plain, red, green, yellow, blue, magenta, cyan or dim (highlight_output in settings.hor turns the lot on).", 4),
    ApiFunction::new("history", "", "The lines run in every shell, the oldest first.", 0),
    ApiFunction::new("clear_history", "", "Forgets the history, the file with it.", 0),
    ApiFunction::new("profiles", "", "The ids of the profiles there are.", 0),
    ApiFunction::new("profile_name", "id", "What a profile is called.", 1),
    ApiFunction::new("profile", "id, name, command, icon?", "Adds a profile, a shell to open tabs of.", 4),
    ApiFunction::new("default_profile", "id?", "The profile a new tab opens, set when one is given.", 1),
    ApiFunction::new("current_profile", "", "The id of the focused terminal's profile.", 0),
    ApiFunction::new("palette", "", "The command palette.", 0),
    ApiFunction::new("choose", "title, [texts], func(index)", "Asks for one of a list, calls the function with the place of the one picked.", 3),
    ApiFunction::new("ask", "title, message, text, func(text)", "Asks for a line of text, starting from one, calls the function with what was given.", 4),
    ApiFunction::new("ask_rename", "", "Asks for a new name for the open tab.", 0),
    ApiFunction::new("new_tab_with", "", "Asks which shell and opens a tab of it.", 0),
    ApiFunction::new("keys", "", "Every command with its key, in a list, a pick runs it.", 0),
    ApiFunction::new("plugins", "", "Every plugin, a pick switches it on or off.", 0),
    ApiFunction::new("open_settings", "", "Puts the program's settings window up at the terminal's settings, or opens settings.hor to edit in one that hasn't a window.", 0),
    ApiFunction::new("open_keys", "", "Opens the user's keys.hor to edit, taken in as it is saved.", 0),
    ApiFunction::new("open", "path, line?", "Opens a file to edit at a line, in Hex or the editor Hex is.", 2),
    ApiFunction::new("edit_plugin", "", "Opens the plugin that asks to edit, started again as it is saved.", 0),
    ApiFunction::new("zoom", "steps", "The terminals' text bigger by so many steps, smaller by fewer than none, 0 for the size it comes at.", 1),
    ApiFunction::new("say", "text", "Says something in the status bar.", 1),
    ApiFunction::new("notify", "text, error?", "Puts a card up in the corner.", 2),
    ApiFunction::new("setting", "key", "A setting of settings.hor by its key.", 1),
    ApiFunction::new("set_setting", "key, value", "Sets a setting and keeps it in settings.hor.", 2),
    ApiFunction::new("every_tick", "func(terminal, seconds)", "Calls a function every tick of the program with how long the tick was.", 1),
];

/// The functions of the commands of a shell as blocks, jumping, searching and putting a line on the prompt.
pub const BLOCK_FUNCTIONS: &[ApiFunction] = &[
    ApiFunction::new("jump_command", "direction", "The command before (-1) or after (1) the top of the view scrolled to, false when there is none that way.", 1),
    ApiFunction::new("select_output", "", "Selects what the last command wrote.", 0),
    ApiFunction::new("copy_output", "", "Copies what the last command wrote.", 0),
    ApiFunction::new("rerun", "", "Runs the last command again.", 0),
    ApiFunction::new("list_commands", "", "What ran in the focused terminal in a list, a pick scrolls to it.", 0),
    ApiFunction::new("blocks", "", "The commands of the focused terminal, { command, exit, row, guessed } each, the oldest first.", 0),
    ApiFunction::new("output_of", "index?", "What a command wrote, by its place in blocks(), the last that ran when none is given.", 1),
    ApiFunction::new("scroll", "rows or \"top\" or \"bottom\"", "Scrolls the focused terminal, up by rows more than none.", 1),
    ApiFunction::new("find", "text?", "Looks for a text in all of the focused terminal, asked for when none is given, every match lit.", 1),
    ApiFunction::new("find_next", "direction?", "The next match (1) or the one before (-1).", 1),
    ApiFunction::new("find_clear", "", "Lets the matches of a find go.", 0),
    ApiFunction::new("history_search", "", "Every line every shell ran in a list, a pick goes on the prompt.", 0),
    ApiFunction::new("put_on_prompt", "line", "Puts a line on the focused shell's prompt in place of what is typed there.", 1),
    ApiFunction::new("run_in_split", "", "Runs the line being typed in a new split on the right.", 0),
    ApiFunction::new("broadcast", "", "Typing into every pane of the tab at once, on and off, true when it is on.", 0),
];

/// Every function of the terminal object, the core's and then the blocks'.
pub fn functions() -> impl Iterator<Item = &'static ApiFunction> {
    CORE_FUNCTIONS.iter().chain(BLOCK_FUNCTIONS)
}

/// The names on the terminal object, functions and constants.
pub fn names() -> impl Iterator<Item = &'static str> {
    functions().map(|f| f.name).chain(CONSTANTS.iter().map(|c| c.0))
}

/// The function by its name.
#[must_use]
pub fn function(name: &str) -> Option<&'static ApiFunction> {
    functions().find(|f| f.name == name)
}
