//! The call a plugin makes on the terminal object, answered: one arm for each member of [`spec`], each with the
//! arguments checked and the effect made, in the host's state or on the application's panel. A member that is not in the
//! table is [`HostError::Unknown`], so nothing a plugin can say reaches anything the table doesn't list.

use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use horizon_hidl::Value;

use super::core::{HostState, Pending, Prompt, Then};
use super::error::HostError;
use super::panel::{
    BlockInfo, Direction, SplitKind, TerminalPanel, TerminalView, TuiPlace, TuiTarget,
};
use super::spec;
use crate::hidl::plugin::PluginHost;
use crate::output_rules::{OutputColour, OutputRule};
use crate::problems::ProblemMatcher;
use crate::profiles::{ProfileSet, TerminalProfile};

/// What a plugin's call is answered with: the host's state and the application's panel for the length of the call.
pub(super) struct Bridge<'a> {
    state: &'a mut HostState,
    panel: &'a mut dyn TerminalPanel,
}

impl<'a> Bridge<'a> {
    pub fn new(state: &'a mut HostState, panel: &'a mut dyn TerminalPanel) -> Self {
        Self { state, panel }
    }
}

impl PluginHost for Bridge<'_> {
    fn call(&mut self, plugin: &str, member: &str, args: &[Value]) -> Result<Value, String> {
        dispatch(self.state, &mut *self.panel, plugin, member, args).map_err(String::from)
    }
}

/// Something said to the user as an error: on the panel's card when it has one, else kept for the application.
pub(super) fn say_error(state: &mut HostState, panel: &mut dyn TerminalPanel, text: &str) {
    if panel.notify(text, true).is_err() {
        state.message(text, true);
    }
}

pub(super) fn say(state: &mut HostState, panel: &mut dyn TerminalPanel, text: &str) {
    if panel.say(text).is_err() {
        state.message(text, false);
    }
}

/// Turns the arrows' history over, the way the C# core plugin's `history_toggle` does: on when the setting is off,
/// and says which it is now.
pub(super) fn toggle_history(state: &mut HostState, panel: &mut dyn TerminalPanel) {
    let on = state.settings.get("history") == Some(Value::Bool(false));
    let outcome = state
        .settings
        .set("history", &Value::Bool(on))
        .map(|()| state.settings.apply())
        .map_err(HostError::BadArguments)
        .and_then(|()| {
            state.settings.save().map_err(|why| {
                HostError::failed(format!("history_toggle: set for now but couldn't be saved, {why}"))
            })
        });
    let text = if on {
        "Up and Down step the history of every shell"
    } else {
        "Up and Down go to the shell"
    };
    say(state, panel, text);
    if let Err(error) = outcome {
        say_error(state, panel, &error.to_string());
    }
}

/// The arguments of one call, read as the C# host reads them (`args.Text(0)`) with the errors saying which call.
struct Args<'a> {
    member: &'a str,
    values: &'a [Value],
}

impl<'a> Args<'a> {
    fn has(&self, at: usize) -> bool {
        self.values.get(at).is_some_and(|v| *v != Value::Null)
    }

    fn wrong(&self, why: impl std::fmt::Display) -> HostError {
        HostError::bad(format!("{}: {why}", self.member))
    }

    fn text(&self, at: usize) -> Result<&'a str, HostError> {
        match self.values.get(at) {
            Some(Value::String(text)) => Ok(text),
            Some(Value::Null) | None => Err(self.wrong(format!(
                "argument {} is missing, it is a text.",
                at + 1
            ))),
            Some(_) => Err(self.wrong(format!("argument {} is not a text.", at + 1))),
        }
    }

    fn text_or(&self, at: usize, default: &'a str) -> Result<&'a str, HostError> {
        if self.has(at) {
            self.text(at)
        } else {
            Ok(default)
        }
    }

    fn number(&self, at: usize) -> Result<f64, HostError> {
        match self.values.get(at) {
            Some(Value::Number(n)) if n.is_finite() => Ok(*n),
            Some(Value::Null) | None => Err(self.wrong(format!(
                "argument {} is missing, it is a number.",
                at + 1
            ))),
            Some(_) => Err(self.wrong(format!("argument {} is not a number.", at + 1))),
        }
    }

    fn number_or(&self, at: usize, default: f64) -> Result<f64, HostError> {
        if self.has(at) {
            self.number(at)
        } else {
            Ok(default)
        }
    }

    fn integer(&self, at: usize) -> Result<i64, HostError> {
        Ok(self.number(at)? as i64)
    }

    fn flag_or(&self, at: usize, default: bool) -> Result<bool, HostError> {
        match self.values.get(at) {
            Some(Value::Bool(b)) => Ok(*b),
            Some(Value::Null) | None => Ok(default),
            Some(_) => Err(self.wrong(format!(
                "argument {} is not true or false.",
                at + 1
            ))),
        }
    }

    fn function(&self, at: usize) -> Result<Value, HostError> {
        match self.values.get(at) {
            Some(function @ Value::Function(_)) => Ok(function.clone()),
            _ => Err(self.wrong(format!("argument {} is not a function.", at + 1))),
        }
    }
}

/// A value as the text a list shows it as.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{}", *n as i64),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_owned(),
        other => format!("{other:?}"),
    }
}

fn list(items: impl IntoIterator<Item = String>) -> Value {
    Value::Array(items.into_iter().map(Value::String).collect())
}

fn focused<'p>(
    panel: &'p mut dyn TerminalPanel,
    member: &str,
) -> Result<&'p mut dyn TerminalView, HostError> {
    panel.focused_view().ok_or_else(|| {
        HostError::NeedsFocusedView(format!(
            "{member}: there is no focused terminal to do it to."
        ))
    })
}

/// The last block that has a command, the one `select_output`, `copy_output` and `rerun` mean.
fn last_run(view: &dyn TerminalView) -> Result<Option<(usize, BlockInfo)>, HostError> {
    let blocks = view.blocks()?;
    Ok(blocks
        .into_iter()
        .enumerate()
        .rfind(|(_, block)| !block.command.is_empty()))
}

/// A line put on the focused shell's prompt in place of what is typed there, as many backspaces as that and the line.
pub(super) fn put_on_prompt(panel: &mut dyn TerminalPanel, line: &str) -> Result<(), HostError> {
    let view = focused(panel, "put_on_prompt")?;
    let typed = view.typed_line()?.chars().count();
    view.send(&format!("{}{line}", "\u{7f}".repeat(typed)));
    Ok(())
}

fn current_tab(panel: &dyn TerminalPanel, member: &str) -> Result<usize, HostError> {
    panel
        .current_tab()
        .ok_or_else(|| HostError::failed(format!("{member}: no tab is open.")))
}

fn tab_in_range(panel: &dyn TerminalPanel, args: &Args, at: usize) -> Result<usize, HostError> {
    let index = args.integer(at)?;
    let count = panel.tab_titles().len();
    usize::try_from(index)
        .ok()
        .filter(|i| *i < count)
        .ok_or_else(|| args.wrong(format!("there is no tab {index}, there are {count}.")))
}

fn direction(args: &Args, at: usize) -> Result<Direction, HostError> {
    let word = args.text(at)?;
    Direction::parse(word)
        .ok_or_else(|| args.wrong(format!("left, right, up or down, not {word}.")))
}

/// Whether a path is in a folder, looked at with links followed where the files are there.
fn inside(path: &Path, root: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(path).starts_with(canon(root))
}

/// The path a plugin asked for, made absolute against its own folder and checked to be in a place it may ask for: its
/// folder or one of `roots`. No `..` gets past it.
fn allowed(
    state: &HostState,
    plugin: &str,
    path: &str,
    roots: &[PathBuf],
    member: &str,
) -> Result<PathBuf, HostError> {
    if path.is_empty() {
        return Err(HostError::bad(format!("{member}: the path is empty.")));
    }
    let folder = state
        .folders
        .iter()
        .find(|(id, _)| id == plugin)
        .map(|(_, f)| f.clone());
    let wanted = Path::new(path);
    if wanted.components().any(|c| c == Component::ParentDir) {
        return Err(HostError::denied(format!(
            "{member}: '{path}' goes up out of its folder."
        )));
    }
    let full = if wanted.is_absolute() {
        wanted.to_path_buf()
    } else {
        match &folder {
            Some(folder) => folder.join(wanted),
            None => {
                return Err(HostError::denied(format!(
                    "{member}: '{path}' is relative and there is no plugin folder to read it against."
                )));
            }
        }
    };
    let permitted = folder
        .iter()
        .chain(roots.iter())
        .any(|root| inside(&full, root));
    if permitted {
        Ok(full)
    } else {
        Err(HostError::denied(format!(
            "{member}: '{path}' is not in a place a plugin may open, its own folder or one the program lists."
        )))
    }
}

fn tui_names(state: &HostState) -> Vec<String> {
    let mut names: Vec<String> = crate::tui::SHIPPED
        .iter()
        .map(|n| (*n).to_owned())
        .collect();
    for folder in &state.options.tui_folders {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("hor"))
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && stem != "widgets"
                && !names.iter().any(|n| n.eq_ignore_ascii_case(stem))
            {
                names.push(stem.to_owned());
            }
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    names
}

fn resolve_tui(
    state: &HostState,
    plugin: &str,
    name: &str,
) -> Result<Option<TuiTarget>, HostError> {
    // `tui::shipped` gives the program's source, the host keeps its name
    if crate::tui::shipped(name).is_some()
        && let Some(known) = crate::tui::SHIPPED.iter().find(|shipped| **shipped == name)
    {
        return Ok(Some(TuiTarget::Shipped(known)));
    }
    let wants_path = name.to_ascii_lowercase().ends_with(".hor") || name.contains(['/', '\\']);
    if wants_path {
        let file = allowed(state, plugin, name, &state.options.tui_folders, "tui")?;
        return Ok(file.is_file().then_some(TuiTarget::File(file)));
    }
    for folder in &state.options.tui_folders {
        let file = folder.join(format!("{name}.hor"));
        if file.is_file() {
            return Ok(Some(TuiTarget::File(file)));
        }
    }
    Ok(None)
}

fn remember_question(state: &mut HostState, then: Then) -> u64 {
    let id = state.next_prompt;
    state.next_prompt += 1;
    state.prompts.push(Prompt { id, then });
    id
}

/// Asks for one of a list: the panel is asked first, and only when it took the question is it waiting for an answer.
fn choose(
    state: &mut HostState,
    panel: &mut dyn TerminalPanel,
    title: &str,
    message: &str,
    items: &[String],
    then: Then,
) -> Result<(), HostError> {
    panel.choose(state.next_prompt, title, message, items)?;
    remember_question(state, then);
    Ok(())
}

fn ask(
    state: &mut HostState,
    panel: &mut dyn TerminalPanel,
    title: &str,
    message: &str,
    initial: &str,
    then: Then,
) -> Result<(), HostError> {
    panel.ask_text(state.next_prompt, title, message, initial)?;
    remember_question(state, then);
    Ok(())
}

fn open(panel: &mut dyn TerminalPanel, path: &Path, line: usize) -> Result<Value, HostError> {
    panel.open_file(path, line)?;
    Ok(Value::Null)
}

fn profile_called(
    state: &HostState,
    args: &Args,
    at: usize,
) -> Result<TerminalProfile, HostError> {
    let id = args.text(at)?;
    state
        .profiles
        .profile_called(id)
        .cloned()
        .ok_or_else(|| args.wrong(format!("no profile called {id}.")))
}

/// One call on the terminal object. `plugin` is the folder name of whoever makes it, empty for the host's own commands.
#[allow(clippy::too_many_lines)]
pub(super) fn dispatch(
    state: &mut HostState,
    panel: &mut dyn TerminalPanel,
    plugin: &str,
    member: &str,
    values: &[Value],
) -> Result<Value, HostError> {
    let Some(function) = spec::function(member) else {
        // Not the terminal's own: one the application added, or nothing
        return super::members::call(&mut state.members, plugin, member, values);
    };
    if values.len() > function.arity {
        return Err(HostError::bad(format!(
            "{member} takes at most {} arguments, not {}.",
            function.arity,
            values.len()
        )));
    }
    let args = Args { member, values };
    let null = Ok(Value::Null);

    match member {
        // ----- Commands
        "command" => {
            let name = args.text(0)?;
            let title = args.text(1)?;
            let callback = args.function(2)?;
            let key = args.text_or(3, "")?;
            if name.is_empty() || name.chars().any(char::is_whitespace) {
                return Err(args.wrong("a command's name is one word, like new_tab."));
            }
            if plugin.is_empty() {
                return Err(HostError::denied(
                    "command: only a plugin registers commands this way.",
                ));
            }
            let owner = state.owner_of(plugin);
            let queue = Rc::clone(&state.queue);
            let who = plugin.to_owned();
            state.commands.register(
                name,
                if title.is_empty() { name } else { title },
                move || {
                    queue.borrow_mut().push_back(Pending::Call {
                        plugin: who.clone(),
                        function: callback.clone(),
                        args: Vec::new(),
                        terminal_first: true,
                    });
                },
                key,
                Some(owner),
            );
            for problem in state.commands.take_problems() {
                state.message(problem, true);
            }
            null
        }
        "run" => Ok(Value::Bool(state.commands.run(args.text(0)?))),
        "commands" => Ok(list(
            state.commands.all().iter().map(|c| c.name().to_owned()),
        )),
        "key_of" => Ok(Value::String(
            state.commands.key_of(args.text(0)?).to_owned(),
        )),

        // ----- Tabs
        "new_tab" => {
            let profile = if args.has(0) {
                Some(profile_called(state, &args, 0)?)
            } else {
                state.profiles.usual().cloned()
            };
            let folder = if args.has(1) { Some(args.text(1)?) } else { None };
            let index = panel.new_tab(profile.as_ref(), folder)?;
            Ok(Value::Number(index as f64))
        }
        "close_tab" => {
            let index = if args.has(0) {
                tab_in_range(panel, &args, 0)?
            } else {
                current_tab(panel, member)?
            };
            panel.close_tab(index)?;
            null
        }
        "next_tab" | "previous_tab" => {
            let count = panel.tab_titles().len();
            let at = current_tab(panel, member)?;
            let to = if member == "next_tab" {
                (at + 1) % count
            } else {
                (at + count - 1) % count
            };
            panel.select_tab(to)?;
            null
        }
        "select_tab" => {
            let index = tab_in_range(panel, &args, 0)?;
            panel.select_tab(index)?;
            null
        }
        "rename_tab" => {
            let title = args.text_or(0, "")?;
            let at = current_tab(panel, member)?;
            panel.rename_tab(at, title)?;
            null
        }
        "move_tab" => {
            let to = tab_in_range(panel, &args, 0)?;
            let at = current_tab(panel, member)?;
            panel.move_tab(at, to)?;
            null
        }
        "step_tab" => {
            let by = args.integer(0)?;
            let count = panel.tab_titles().len() as i64;
            let at = current_tab(panel, member)? as i64;
            let to = (at + by).clamp(0, count - 1);
            if to != at {
                panel.move_tab(at as usize, to as usize)?;
            }
            null
        }
        "tab" => Ok(Value::Number(
            panel.current_tab().map_or(-1.0, |t| t as f64),
        )),
        "tabs" => Ok(list(panel.tab_titles())),

        // ----- Panes
        "split" => {
            let kind = match args.text_or(0, "right")? {
                "right" | "horizontal" => SplitKind::Right,
                "down" | "vertical" => SplitKind::Down,
                other => return Err(args.wrong(format!("split right or down, not {other}."))),
            };
            let profile = if args.has(1) {
                Some(profile_called(state, &args, 1)?)
            } else {
                None
            };
            Ok(Value::Bool(panel.split(kind, profile.as_ref())?))
        }
        "close_pane" => {
            panel.close_pane()?;
            null
        }
        "focus" => Ok(Value::Bool(panel.focus_neighbour(direction(&args, 0)?)?)),
        "swap_pane" => Ok(Value::Bool(panel.swap_neighbour(direction(&args, 0)?)?)),
        "panes" => Ok(Value::Number(panel.pane_count() as f64)),
        "zoom_pane" => {
            panel.toggle_zoom()?;
            null
        }
        "rename_pane" => {
            focused(panel, member)?;
            if args.has(0) {
                panel.rename_pane(args.text(0)?)?;
            } else {
                ask(
                    state,
                    panel,
                    "Rename the pane",
                    "What the pane says in its corner instead of what the shell calls it, nothing for that.",
                    "",
                    Then::RenamePane,
                )?;
            }
            null
        }
        "pane_title" => Ok(Value::String(
            panel
                .focused_view()
                .map_or_else(String::new, |v| v.pane_title()),
        )),
        "tui" => {
            let name = args.text(0)?;
            let place = match args.text_or(1, "tab")? {
                "tab" => TuiPlace::Tab,
                "split" => TuiPlace::Split,
                "down" => TuiPlace::Down,
                other => {
                    return Err(args.wrong(format!(
                        "a program goes in a tab, a split or down, not {other}."
                    )));
                }
            };
            match resolve_tui(state, plugin, name)? {
                Some(target) => {
                    panel.run_tui(&target, place)?;
                    Ok(Value::Bool(true))
                }
                None => {
                    say(state, panel, &format!("there is no program called {name}"));
                    Ok(Value::Bool(false))
                }
            }
        }
        "tuis" => Ok(list(tui_names(state))),

        // ----- The focused terminal
        "write" => {
            let text = args.text(0)?;
            focused(panel, member)?.send(text);
            null
        }
        "send" => {
            let line = args.text(0)?;
            focused(panel, member)?.send(&format!("{line}\r"));
            null
        }
        "feed" => {
            let text = args.text(0)?;
            focused(panel, member)?.feed(text);
            null
        }
        "screen" => Ok(Value::String(
            panel
                .focused_view()
                .map_or_else(String::new, |v| v.screen_text()),
        )),
        "selection" => Ok(Value::String(
            panel
                .focused_view()
                .map_or_else(String::new, |v| v.selection()),
        )),
        "copy" => {
            let selected = focused(panel, member)?.selection();
            if !selected.is_empty() {
                panel.copy_text(&selected)?;
            }
            null
        }
        "title" => Ok(Value::String(
            panel.focused_view().map_or_else(String::new, |v| v.title()),
        )),
        "columns" => Ok(Value::Number(
            panel.focused_view().map_or(0, |v| v.columns()) as f64,
        )),
        "rows" => Ok(Value::Number(
            panel.focused_view().map_or(0, |v| v.rows()) as f64,
        )),
        "running" => Ok(Value::Bool(
            panel.focused_view().is_some_and(|v| v.running()),
        )),
        "folder" => Ok(Value::String(
            panel
                .focused_view()
                .map_or_else(String::new, |v| v.folder()),
        )),

        "problem_matcher" => {
            let name = args.text(0)?;
            let place = if args.has(2) { Some(args.text(2)?) } else { None };
            let matcher = ProblemMatcher::new(name, args.text(1)?, place)
                .map_err(|e| args.wrong(format!("that pattern doesn't read, {e}")))?;
            state.matchers.retain(|m| m.name != name);
            state.matchers.push(matcher);
            state.matchers_version += 1;
            null
        }
        "output_rule" => {
            let word = args.text(2)?;
            let colour = OutputColour::from_name(word);
            if colour == OutputColour::None {
                return Err(args.wrong(format!(
                    "'{word}' is no colour, red, green, yellow, blue, magenta, cyan or dim"
                )));
            }
            let rule = OutputRule::new(
                args.text(0)?,
                args.text(1)?,
                colour,
                args.flag_or(3, false)?,
                false,
            )
            .map_err(|e| args.wrong(format!("that pattern doesn't read, {e}")))?;
            state.highlighter.add(rule);
            null
        }

        // ----- The history
        "history" => Ok(list(state.history.lines().iter().cloned())),
        "clear_history" => {
            state.history.clear();
            if let Some(why) = state.history.last_error() {
                return Err(HostError::failed(format!(
                    "clear_history: the file couldn't be written, {why}"
                )));
            }
            null
        }

        // ----- Profiles
        "profiles" => Ok(list(
            state.profiles.profiles().iter().map(|p| p.id.clone()),
        )),
        "profile_name" => Ok(Value::String(
            state
                .profiles
                .profile_called(args.text(0)?)
                .map_or_else(String::new, |p| p.name.clone()),
        )),
        "profile" => {
            let id = args.text(0)?;
            let profile = TerminalProfile::new(args.text(1)?, args.text(2)?)
                .with_id(id)
                .with_icon(args.text_or(3, "terminal")?)
                .with_tag(plugin);
            // The usual profile is kept when somebody chose it, and left to be the first when nobody did
            let explicit = state.profiles.usual().map(|u| u.id.clone()).filter(|u| {
                state
                    .profiles
                    .profiles()
                    .first()
                    .map_or(true, |first| first.id != *u)
            });
            let mut rebuilt = ProfileSet::new();
            for existing in state.profiles.profiles().iter().filter(|p| p.id != id) {
                rebuilt.add(existing.clone());
            }
            rebuilt.add(profile);
            rebuilt.set_default(explicit.as_deref());
            state.profiles = rebuilt;
            null
        }
        "default_profile" => {
            if args.has(0) {
                let picked = profile_called(state, &args, 0)?.id;
                state.profiles.set_default(Some(&picked));
                state
                    .settings
                    .set("profile", &Value::String(picked))
                    .map_err(|why| {
                        HostError::failed(format!(
                            "default_profile: it is the usual one for now but couldn't be kept, {why}"
                        ))
                    })?;
                state.settings.apply();
                state.settings.save().map_err(|why| {
                    HostError::failed(format!(
                        "default_profile: it is the usual one for now but couldn't be saved, {why}"
                    ))
                })?;
            }
            Ok(Value::String(
                state
                    .profiles
                    .usual()
                    .map_or_else(String::new, |p| p.id.clone()),
            ))
        }
        "current_profile" => Ok(Value::String(
            panel
                .focused_view()
                .map_or_else(String::new, |v| v.profile_id()),
        )),

        // ----- What the program is asked
        "palette" => {
            panel.palette()?;
            null
        }
        "choose" => {
            let title = args.text(0)?;
            let Some(Value::Array(texts)) = values.get(1) else {
                return Err(args.wrong(
                    "choose wants a title, a list of texts and a function of the place of the one picked.",
                ));
            };
            let picked = args.function(2)?;
            let items: Vec<String> = texts.iter().map(plain).collect();
            choose(
                state,
                panel,
                title,
                "",
                &items,
                Then::Plugin {
                    plugin: plugin.to_owned(),
                    function: picked,
                },
            )?;
            null
        }
        "ask" => {
            let answered = args.function(3)?;
            ask(
                state,
                panel,
                args.text(0)?,
                args.text_or(1, "")?,
                args.text_or(2, "")?,
                Then::Plugin {
                    plugin: plugin.to_owned(),
                    function: answered,
                },
            )?;
            null
        }
        "ask_rename" => {
            let at = current_tab(panel, member)?;
            let title = panel.tab_titles().get(at).cloned().unwrap_or_default();
            ask(
                state,
                panel,
                "Rename the tab",
                "What the tab says instead of what its shell calls it, nothing for that.",
                &title,
                Then::RenameTab(at),
            )?;
            null
        }
        "new_tab_with" => {
            let profiles = state.profiles.profiles();
            if profiles.is_empty() {
                return Err(HostError::failed(
                    "new_tab_with: there is no shell to open a tab of.",
                ));
            }
            let names: Vec<String> = profiles.iter().map(|p| p.name.clone()).collect();
            let ids = profiles.iter().map(|p| p.id.clone()).collect();
            choose(
                state,
                panel,
                "New tab",
                "Which shell to open",
                &names,
                Then::NewTabWith(ids),
            )?;
            null
        }
        "keys" => {
            let all = state.commands.all();
            let names: Vec<String> = all.iter().map(|c| c.name().to_owned()).collect();
            let items: Vec<String> = all
                .iter()
                .map(|c| {
                    if c.key().is_empty() {
                        c.title().to_owned()
                    } else {
                        format!("{}   {}", c.title(), c.key())
                    }
                })
                .collect();
            choose(
                state,
                panel,
                "Keys",
                "Every command with its key, a pick runs it",
                &items,
                Then::RunCommand(names),
            )?;
            null
        }
        "plugins" => {
            let rows = state.plugin_list.clone();
            let items: Vec<String> = rows
                .iter()
                .map(|r| format!("{}   {}", r.name, if r.enabled { "on" } else { "off" }))
                .collect();
            let ids = rows.into_iter().map(|r| r.id).collect();
            choose(
                state,
                panel,
                "Plugins",
                "A pick switches it on or off",
                &items,
                Then::TogglePlugin(ids),
            )?;
            null
        }
        "open_settings" => match panel.show_settings() {
            Err(HostError::Unsupported(why)) => match state.options.settings_file.clone() {
                Some(file) => {
                    // A settings file that is not there yet is made by saving, so there is one to open
                    if !file.exists() {
                        if let Err(why) = state.settings.save() {
                            return Err(HostError::failed(format!(
                                "{} couldn't be made, {why}",
                                file.display()
                            )));
                        }
                    }
                    open(panel, &file, 0)
                }
                None => Err(HostError::Unsupported(why)),
            },
            other => other.map(|()| Value::Null),
        },
        "open_keys" => match state
            .options
            .keys_files
            .last()
            .or(state.options.keys_file.as_ref())
            .cloned()
        {
            Some(file) => {
                make_keys_file(&file)?;
                open(panel, &file, 0)
            }
            None => Err(HostError::unsupported(
                "open_keys: this program has no keys file.",
            )),
        },
        "open" => {
            let roots = state.options.open_roots.clone();
            let path = allowed(state, plugin, args.text(0)?, &roots, member)?;
            let line = usize::try_from(args.number_or(1, 0.0)? as i64).unwrap_or(0);
            open(panel, &path, line)
        }
        "edit_plugin" => {
            let folder = state
                .folders
                .iter()
                .find(|(id, _)| id == plugin)
                .map(|(_, f)| f.clone())
                .ok_or_else(|| {
                    HostError::failed("edit_plugin: it asks for a plugin and none is asking.")
                })?;
            open(panel, &folder.join(crate::hidl::plugin::FILE), 0)
        }
        "zoom" => {
            panel.zoom(args.number(0)? as f32)?;
            null
        }

        // ----- Talking
        "say" => {
            let text = args.text_or(0, "")?;
            say(state, panel, text);
            null
        }
        "notify" => {
            let text = args.text_or(0, "")?;
            let error = args.flag_or(1, false)?;
            if panel.notify(text, error).is_err() {
                state.message(text, error);
            }
            null
        }

        // ----- Settings
        "setting" => {
            let key = args.text(0)?;
            state
                .settings
                .get(key)
                .ok_or_else(|| args.wrong(format!("no setting called {key}.")))
        }
        "set_setting" => {
            let key = args.text(0)?;
            let Some(value) = values.get(1).filter(|v| **v != Value::Null) else {
                return Err(args.wrong("argument 2 is missing, the value."));
            };
            state
                .settings
                .set(key, value)
                .map_err(HostError::BadArguments)?;
            state.settings.apply();
            state.settings.save().map_err(|why| {
                HostError::failed(format!(
                    "set_setting: {key} is set for now but couldn't be saved, {why}"
                ))
            })?;
            null
        }
        "every_tick" => {
            let callback = args.function(0)?;
            state.ticking.push((plugin.to_owned(), callback));
            null
        }

        // ----- Blocks
        "jump_command" => {
            let way = if args.number_or(0, -1.0)? < 0.0 { -1 } else { 1 };
            Ok(Value::Bool(focused(panel, member)?.jump_command(way)?))
        }
        "select_output" => {
            let view = focused(panel, member)?;
            let Some((index, _)) = last_run(view)? else {
                return Err(HostError::failed(
                    "select_output: no command has run in this terminal.",
                ));
            };
            let wrote = view.select_output(index)?;
            if !wrote {
                say(state, panel, "the last command wrote nothing");
            }
            null
        }
        "copy_output" => {
            let view = focused(panel, member)?;
            let Some((index, block)) = last_run(view)? else {
                return Err(HostError::failed(
                    "copy_output: no command has run in this terminal.",
                ));
            };
            let output = view.output_of(index)?;
            panel.copy_text(&output)?;
            let words = if output.is_empty() {
                "the last command wrote nothing".to_owned()
            } else {
                format!("copied what {} wrote", block.command)
            };
            say(state, panel, &words);
            null
        }
        "rerun" => {
            let view = focused(panel, member)?;
            let Some((_, block)) = last_run(view)? else {
                return Err(HostError::failed(
                    "rerun: no command has run in this terminal.",
                ));
            };
            put_on_prompt(panel, &block.command)?;
            focused(panel, member)?.send("\r");
            null
        }
        "list_commands" => {
            let view = focused(panel, member)?;
            let blocks = view.blocks()?;
            let shown: Vec<(usize, &BlockInfo)> = blocks
                .iter()
                .enumerate()
                .filter(|(_, b)| !b.command.is_empty())
                .rev()
                .collect();
            if shown.is_empty() {
                say(state, panel, "no commands run yet");
                return null;
            }
            let items: Vec<String> = shown
                .iter()
                .map(|(_, b)| match b.exit {
                    None => format!("... {}", b.command),
                    Some(0) => format!("ok  {}", b.command),
                    Some(code) => format!("failed  {}   (ended {code})", b.command),
                })
                .collect();
            let indices = shown.iter().map(|(i, _)| *i).collect();
            choose(
                state,
                panel,
                "Commands",
                "What ran in this terminal, the newest first, a pick scrolls to it",
                &items,
                Then::ScrollToBlock(indices),
            )?;
            null
        }
        "blocks" => {
            let Some(view) = panel.focused_view() else {
                return Ok(Value::Array(Vec::new()));
            };
            Ok(Value::Array(
                view.blocks()?
                    .into_iter()
                    .map(|b| {
                        Value::Object(vec![
                            ("command".to_owned(), Value::String(b.command)),
                            (
                                "exit".to_owned(),
                                b.exit.map_or(Value::Null, |c| Value::Number(f64::from(c))),
                            ),
                            ("row".to_owned(), Value::Number(b.row as f64)),
                            ("guessed".to_owned(), Value::Bool(b.guessed)),
                        ])
                    })
                    .collect(),
            ))
        }
        "output_of" => {
            let Some(view) = panel.focused_view() else {
                return Ok(Value::String(String::new()));
            };
            let count = view.blocks()?.len() as i64;
            let at = if args.has(0) {
                args.integer(0)?
            } else {
                count - 2
            };
            Ok(Value::String(match usize::try_from(at) {
                Ok(index) if (index as i64) < count => view.output_of(index)?,
                _ => String::new(),
            }))
        }
        "scroll" => {
            let view = focused(panel, member)?;
            match values.first() {
                Some(Value::String(word)) if word == "top" || word == "bottom" => {
                    view.scroll_to_end(word == "top")?;
                }
                Some(Value::Number(_)) => view.scroll(args.integer(0)? as i32)?,
                _ => {
                    return Err(args.wrong("scroll by a number of rows, or to \"top\" or \"bottom\"."));
                }
            }
            null
        }
        "find" => {
            focused(panel, member)?;
            if args.has(0) {
                let text = args.text(0)?;
                let found = focused(panel, member)?.find(text)?;
                let words = if text.is_empty() {
                    "nothing looked for".to_owned()
                } else if found == 0 {
                    format!("{text} isn't there")
                } else {
                    format!("{found} of {text}, F3 for the next")
                };
                say(state, panel, &words);
            } else {
                let initial = focused(panel, member)?.finding();
                ask(
                    state,
                    panel,
                    "Find",
                    "What to look for in all of this terminal, F3 and Shift+F3 step through it",
                    &initial,
                    Then::Find,
                )?;
            }
            null
        }
        "find_next" => {
            let way = if args.number_or(0, 1.0)? < 0.0 { -1 } else { 1 };
            focused(panel, member)?.find_next(way)?;
            null
        }
        "find_clear" => {
            focused(panel, member)?.find_clear()?;
            null
        }
        "history_search" => {
            focused(panel, member)?;
            let lines: Vec<String> = state
                .history
                .lines()
                .iter()
                .rev()
                .take(2000)
                .cloned()
                .collect();
            if lines.is_empty() {
                say(state, panel, "no history yet");
                return null;
            }
            choose(
                state,
                panel,
                "History",
                "Every line a shell has run, the newest first, a pick goes on the prompt",
                &lines.clone(),
                Then::PutOnPrompt(lines),
            )?;
            null
        }
        "put_on_prompt" => {
            put_on_prompt(panel, args.text(0)?)?;
            null
        }
        "run_in_split" => {
            let view = focused(panel, member)?;
            let typed = view.typed_line()?;
            if typed.trim().is_empty() {
                say(state, panel, "nothing typed to run in a split");
                return null;
            }
            view.send(&"\u{7f}".repeat(typed.chars().count()));
            if panel.split(SplitKind::Right, None)? {
                focused(panel, member)?.send(&format!("{typed}\r"));
            }
            null
        }
        "broadcast" => {
            let on = panel.toggle_broadcast()?;
            let words = if on {
                format!("typing into all {} panes of the tab", panel.pane_count())
            } else {
                "typing into one pane again".to_owned()
            };
            say(state, panel, &words);
            Ok(Value::Bool(on))
        }

        _ => Err(HostError::Unsupported(format!(
            "{member} is in the table of the terminal object and has no answer in this host."
        ))),
    }
}

/// The user's keys file, made with a line of help in it when it is not there yet, so there is something to edit. A file
/// that is there is left as it is.
fn make_keys_file(file: &std::path::Path) -> Result<(), HostError> {
    if file.exists() {
        return Ok(());
    }
    let text = horizon_hidl::HidlDocument::new()
        .comment(
            "Your own keys, a command by its name and the key it goes on, \"\" for none, over the ones that come with the program.\nKeyboard shortcuts lists every command with its name. Taken in the moment it is saved.",
        )
        .define("dusk", None)
        .declare(
            "keys",
            horizon_hidl::HidlObject::new().note("new_tab: \"Ctrl+T\","),
            None,
        )
        .write()
        .map_err(|e| HostError::failed(format!("{} couldn't be made, {e}", file.display())))?;
    if let Some(folder) = file.parent().filter(|f| !f.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)
            .map_err(|e| HostError::failed(format!("{} couldn't be made, {e}", file.display())))?;
    }
    std::fs::write(file, text)
        .map_err(|e| HostError::failed(format!("{} couldn't be made, {e}", file.display())))
}
