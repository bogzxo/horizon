# Terminal plugin host

The C# terminal object a plugin is handed (`TerminalHost.Api.cs` `CoreApi`, `TerminalHost.Blocks.cs` `BlocksFunctions`) as
Rust, with a host that does what each member says. This page says what is real, what is refused and why, what is
different on purpose, and what is not done.

## Where it is

| Part | Where | Needs |
| --- | --- | --- |
| The table of members, their parameters and help | `crates/horizon-terminal/src/hidl/host_api/spec.rs` | `hidl` |
| `TerminalHostCore`: commands, profiles, history, output rules, problem matchers, callbacks, questions, plugins | `.../host_api/core.rs` | `hidl` |
| One answer for every member, with the arguments checked | `.../host_api/bridge.rs` | `hidl` |
| What the application provides: `TerminalPanel`, `TerminalView`, `HostSettings` | `.../host_api/panel.rs` | `hidl` |
| `HostError`, the typed refusal | `.../host_api/error.rs` | `hidl` |
| Members that are text (`host`, `version`, `platform`, `plugin_folder`) | `TerminalApi::with_value` in `hidl/plugin.rs` | `hidl` |
| The host over this crate's panes: `TerminalPluginHost`, `TerminalTabs`, `TerminalHostServices` | `crates/horizon-ui/src/terminal_widget/plugin_host.rs` | `terminal-hidl` |
| The settings bridge over a `SettingsSource` (the plugin host's `setting` and the settings program) | `.../plugin_host/settings.rs` | `terminal-hidl` |

The `terminal-hidl` feature of `horizon-ui` is `["horizon-terminal/hidl"]` and the root `editor` feature passes it
through. Nothing is added to the default or minimal builds, and no dependency is added.

## How it fits together

A plugin's call arrives as `PluginHost::call(plugin, member, args)`. The host core checks the member is in the table
(a member that is not is `HostError::Unknown`), checks the number and kind of arguments (`BadArguments`), and then either
changes its own state or asks the application through `TerminalPanel` and `TerminalView`. What the application has no way
of doing is `Unsupported`, what needs a focused terminal and has none is `NeedsFocusedView`, what the host's policy
refuses is `Denied`, and what was tried and did not work is `Failed`. Each is the text of the script's error, so the
plugin sees it, and a plugin that goes wrong is switched off with its commands and the user is told.

A function a plugin hands over (a command, the answer to `choose` or `ask`, an `every_tick` function) is never run from
inside the plugin's own call. It waits in a queue that the application empties with `TerminalHostCore::pump` (or
`TerminalPluginHost::update`, which does that and the ticks), at most 256 callbacks at a time.

## The members

Every one of the 80 names of the C# object is in the table: 61 core functions, 15 blocks functions and the 4 members that
are text. (The inventory this work started from says 77; the C# files list 65 and 15 names, 4 of the first being text, so
76 functions and 4 constants. A test pins the numbers.)

| Members | What they do here |
| --- | --- |
| `command`, `run`, `commands`, `key_of` | Real, on `TerminalCommands`. A plugin's command is queued and run by the next pump with the terminal object as its argument. A name must be one word. A blank title is the name. A key a keys file gave wins, a key that is not one is a message. `run` queues the command and says whether there was one. |
| `new_tab`, `close_tab`, `next_tab`, `previous_tab`, `select_tab`, `rename_tab`, `move_tab`, `step_tab`, `tab`, `tabs` | Real on the application's tabs. An unknown profile is `BadArguments: no profile called x.`, so is a tab out of range. `step_tab` moves the open tab along the strip. |
| `split`, `close_pane`, `focus`, `panes`, `zoom_pane`, `swap_pane`, `rename_pane`, `pane_title` | Real on the open tab's split tree. `rename_pane` with no name asks for one. |
| `tui`, `tuis` | Real. A program is one that comes with the terminal, or a `.hor` file of a folder the application lists, or a path inside those folders or the plugin's own. Anything else is `Denied`. A name nobody has says so and is `false`. |
| `write`, `send`, `feed`, `screen`, `selection`, `copy`, `title`, `columns`, `rows`, `running`, `folder` | Real on the focused terminal (a `TerminalWidget` over the VT emulator). `copy` goes through the application's clipboard. |
| `problem_matcher`, `output_rule` | Real. The pattern is read by the terminal's own pattern engine (`output_rules`, `problems`); a bad pattern or colour is `BadArguments` with the C# words. A rule of the same name replaces the old one. `TerminalPluginHost` puts the rules and matchers on every pane. |
| `history`, `clear_history` | Real, on `HistoryStore` (kept in the file the options name). `line_run` adds to it. |
| `profiles`, `profile_name`, `profile`, `default_profile`, `current_profile` | Real, on `ProfileSet`. `default_profile` sets the setting `profile` through the settings and says so if it could not keep it. |
| `palette`, `choose`, `ask`, `ask_rename`, `new_tab_with`, `keys`, `plugins`, `open_settings`, `open_keys`, `open`, `edit_plugin`, `zoom`, `say`, `notify` | The application's: `TerminalHostServices` in the UI adapter. The ones the application leaves out are `Unsupported`. `say` and `notify` are kept for `take_messages` when there is no place to show them. The answers to `choose` and `ask` come back through `answer_choice` and `answer_text`. |
| `setting`, `set_setting` | Real, through `HostSettings`. In the UI adapter that is a `SettingsSource` and a change is checked against the setting (`UiSetting::coerce`) and has to be what the source answers with afterwards. |
| `every_tick` | Real, called by `tick` with the terminal object and the seconds. |
| `jump_command`, `select_output`, `copy_output`, `rerun`, `list_commands`, `blocks`, `output_of`, `scroll`, `find`, `find_next`, `find_clear`, `history_search`, `put_on_prompt`, `run_in_split`, `broadcast` | Real on the focused terminal's command blocks and scrollback, which need the shell to mark its prompts. `broadcast` is a flag of the tab that `TerminalTabs::type_text` honours. |
| `plugin_folder`, `host`, `version`, `platform` | Text members of the object, as in C#. |

## Differences from C#, on purpose

* A call that acts on the focused terminal when there is none is `NeedsFocusedView`, where C# does nothing. Reading calls
  (`screen`, `columns`, `blocks`) still answer empty. A plugin should know its `write` went nowhere.
* A tab out of range, a profile nobody has, a text where a number is wanted and the like are `BadArguments` in all calls.
  C# ignores some of them (`close_tab(9)`).
* A plugin's callbacks run when the application pumps, never inside the call that registered or asked for them
  (`run("name")` in C# runs the command at once). The plugin runtime is in the middle of a call then, and a callback that
  called `run` on itself would otherwise have no end; `pump` stops at 256.
* `open`, `edit_plugin`, `tui` and the files a program with a screen of its own may open or list are limited to the
  plugin's own folder and the folders the application names (`open_roots`, `tui_folders`). C# opens any path. A plugin
  has the terminal object and nothing else of the host: no process, file or network of its own, and `include` stays in
  its folder.
* `find` with no text asks for it as a line of text; C# opens the find bar. `rename_pane` with no name starts the question
  with an empty text.
* `copy_output` and the copy of `copy` go through the application's clipboard service, a pane has no clipboard of its own.
* The platform is `windows`, `mac` or `linux` from the build's target (a browser build says `linux`).

## What is not done

* Hot reload of a plugin that is saved (`changed_on_disk` exists on the plugin, nothing watches). `open_keys` does not take
  a saved keys file back in.
* Whether a plugin is on or off (`plugins`) lasts for the run; it is not written to the settings.
* Loading `keys.hor` into the commands: `TerminalCommands::load_keys` exists, the host does not call it. The application
  does, before it loads plugins.
* `zoom` calls the application and the application keeps the size; the C# clamp and the saving are the application's.
* The programs with a screen of their own get a real folder listing and the real settings, and `open`, `type` and `say`
  (through requests). `evaluate`, `complete`, `run`, `processes` and `kill` are not provided: they answer that nothing is
  there (the REPL program says so, `git` says programs can't be run). That is on purpose until there is a HIDL runtime and
  a process policy to give them.
* Nothing calls the host yet. `TerminalPluginHost` and `TerminalHostCore` are used only by the two test files; the gallery
  examples, the editor and the samples do not build one, so no running application loads a plugin, pumps it each frame,
  raises `started`, `tabs_changed`, `focus_changed`, `shell_exited`, `theme_changed` or `line_run`, or implements
  `TerminalHostServices`. Wiring that is a separate assignment; the calls to make are listed under "For the wiring".
* The pane layout is the application's: a split is found as a neighbour only after the frame has laid the tab out
  (`TerminalSplits` lays out in `tick` and `event`). A caller that moves focus in the same instant as it splits gets
  `false` from `focus` and `swap_pane`.

## What a script can and cannot do

A plugin only reaches the names in `spec`, one table of 61 core functions, 15 block functions and 4 text members. A name
that is not in it is `Unknown`. What those names do to the host is limited as follows:

* No process, file or network of the plugin's own; `include` stays in the plugin's folder.
* `open`, `edit_plugin` and `tui` take a path only inside the plugin's folder and the folders the application listed, with
  no `..` and a canonical comparison; anything else is `Denied`.
* A program with a screen of its own that is not one of the terminal's own reaches the plugin's roots and its own folder
  and no further: `files` of another folder is empty, `open` of another path is not carried out and the user is told.
* What a program asks is queued as a `TuiRequest` and done by the application when it serves the queue; text typed goes to
  the pane the program was started from, or the tab's keyboard pane when that pane is gone, and nowhere when the tab is
  gone (the user is told).
* A setting is changed only through the application's own settings source and its check; a program's change is accepted
  only if the setting takes it and reads back the same. Secret, list, pair, vector, shortcut and read-only settings are
  not offered to programs.
* A plugin that fails (an error, or more than one second in a call) is switched off and its commands are taken away; the
  user is told.
* A service the application does not have is `Unsupported`, never done another way.

Evidence for these is in the tests named below (`terminal_plugin_contract` for the table, paths and failures,
`terminal_host_integration` for requests, settings and the tab that is gone).

## For the wiring

What an application has to do, none of which exists yet:

1. Build a `TerminalPluginHost` with its `TerminalHostServices` (only `new_pane` is required; every other service defaults
   to `Unsupported`), a `SharedSettings` over its settings source and `TerminalHostOptions` with `open_roots` and
   `tui_folders`.
2. Load the plugin folders with `load_folder`, and `TerminalCommands::load_keys` for `keys.hor` before that.
3. Call `update(seconds)` each frame (it ticks, pumps, serves the program requests and gives the panes the output rules).
4. Raise `started`, `tabs_changed`, `focus_changed`, `shell_exited(code)`, `theme_changed` and `line_run(text)` from the
   events that already exist, and answer a question the host asked with `answer_choice` or `answer_text`.
5. Stable for other owners: `TerminalHostServices`, `TuiRequest` (now has `pane` on `Type`) and `HostSettings`. The
   `TuiHost` a real file picker, process and git program would use is the terminal crate's trait, which this adapter does
   not change.

## Evidence

Filled in from the runs below.

| What | Command | Result |
| --- | --- | --- |
| The terminal object against real in-memory terminals, commands, history, settings, files | `cargo test --locked -p horizon-terminal --features hidl --test terminal_plugin_contract` | 44 passed |
| The plugin runtime's own tests, which the value members touched | `cargo test --locked -p horizon-terminal --features hidl --lib hidl::` | 19 passed |
| The terminal crate without the feature | `cargo check --locked -p horizon-terminal --lib --tests` | clean |
| Wasm | `cargo check --locked -p horizon-terminal --features hidl --target wasm32-unknown-unknown --lib --test terminal_plugin_contract` | clean |
| The UI adapter over real panes and a settings file | `cargo test --locked -p horizon-ui --features terminal-hidl --test terminal_host_integration` | 25 passed |
| Wasm, UI adapter and its test | `cargo check --locked -p horizon-ui --features terminal-hidl --target wasm32-unknown-unknown --lib --test terminal_host_integration` | clean |
| The UI crate with every feature | `cargo check --locked -p horizon-ui --all-features --lib` | clean |
| The UI crate with default features | `cargo check --locked -p horizon-ui --lib` | clean |
| The whole crate with every feature | `cargo check --locked --all-features --lib` (root package) | clean |

The logs of the Wasm and feature checks are in
`C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner21b\` (`wasm-ui-terminal-hidl.log`,
`ui-all-features.log`, `ui-default.log`, `root-all-features.log`); the two test runs were read from the console, not
saved. The mapping rows to the C# tests are in
`manual-next\owner21b.csv`.

Found by the integration run and fixed: a program's typed text went to the split it opened instead of the pane it was
started from; `TerminalTabs::current_index` underflowed with no tab open (`then_some` evaluated `len() - 1`); the first
test version expected a pane to have no profile where it keeps the one its tab opened with.
