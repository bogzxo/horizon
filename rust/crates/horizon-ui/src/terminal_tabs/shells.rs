//! How a shell of the terminal is started, so that it says where its prompts and its commands are, and what the terminal
//! then does for the line typed at them.
//!
//! PowerShell, bash and cmd are helped. The shell of a WSL distribution starts as it is, its folders and programs belong
//! to another system, and so do zsh and fish.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use horizon_terminal::host::TerminalProcessConfig;
use horizon_terminal::line_syntax::{
    CommandLookup, IntegrationInputs, SCRIPTS, Scripts, ShellKind, commands_file, integration_environment, launch_command,
    shell_kind_of,
};
use horizon_terminal::profiles::TerminalProfile;

use super::events::TerminalOptions;
use crate::settings::{DiskStorage, SettingsStorage};
use crate::terminal_widget::{ShellHelp, TerminalWidget};

/// For how many seconds after its start a shell may still write down which commands it has.
const COMMANDS_WITHIN: u32 = 60;

fn is_helped(profile: &TerminalProfile) -> bool {
    !profile.is_wsl()
        && matches!(
            shell_kind_of(profile),
            ShellKind::PowerShell | ShellKind::Bash | ShellKind::Cmd
        )
}

/// Writes the scripts into `folder`, those that aren't there as they should be. None of them is the user's. Each is
/// replaced as a whole, since a shell of another window may be reading it.
pub(super) fn write_scripts(folder: &Path) -> Result<(), String> {
    for (name, text) in SCRIPTS {
        let file = folder.join("shell").join(name);
        let is_there = || std::fs::read(&file).is_ok_and(|there| there == text.as_bytes());
        if !is_there()
            && let Err(error) = DiskStorage.write(&file, text)
            && !is_there()
        {
            return Err(error.to_string());
        }
    }
    Ok(())
}

/// What `profile` is started with in `cwd`. `folder` is where the terminal keeps its files, and none without the help. A
/// shell that can't be helped is started as its profile says.
pub(super) fn start(
    profile: &TerminalProfile,
    cwd: Option<&str>,
    folder: Option<&Path>,
) -> std::io::Result<TerminalProcessConfig> {
    let folder = folder.filter(|_| is_helped(profile));
    let Some(folder) = folder else {
        return profile.process_config(cwd);
    };
    let scripts = folder.join("shell");
    let shown = scripts.to_string_lossy();
    let plan = Scripts {
        folder: &shown,
        windows: cfg!(windows),
        exists: &|path| Path::new(path).is_file(),
    };
    let mut started = profile.clone();
    started.command = launch_command(profile, &plan);
    let mut config = started.process_config(cwd)?;
    let prompt = std::env::var("PROMPT").ok();
    let inputs = IntegrationInputs {
        prompt: prompt.as_deref(),
        ..Default::default()
    };
    let commands = commands_file(profile, &folder.to_string_lossy());
    config.env.extend(
        integration_environment(profile, Some(&commands), true, &inputs)
            .into_iter()
            .map(|(name, value)| (name, Some(value))),
    );
    Ok(config)
}

/// Gives the pane of a shell the colours and the list of words that the settings ask for.
pub(super) fn help(pane: &mut TerminalWidget, profile: &TerminalProfile, options: &TerminalOptions, folder: Option<&Path>) {
    if !is_helped(profile) {
        return;
    }
    let kind = shell_kind_of(profile);
    let help = ShellHelp {
        kind: kind.as_str().to_owned(),
        colour: options.highlight_line && !options.plain_profiles.contains(&profile.id),
        complete: options.completion,
        tools: options.completion_tools.iter().map(str::to_owned).collect(),
        // PowerShell completes its commands and files itself, and better.
        tools_only: kind == ShellKind::PowerShell,
    };
    if pane.shell_help() == Some(&help) {
        return;
    }
    let lookup = pane.set_shell(&help);
    if let Some(folder) = folder {
        keep_told(&lookup, commands_file(profile, &folder.to_string_lossy()).into());
    }
}

/// Reads the commands that the shell has from the file it writes them into, now and when it is written again.
fn keep_told(lookup: &Arc<CommandLookup>, file: PathBuf) {
    let lookup = Arc::downgrade(lookup);
    let work = move || {
        let mut read = None;
        for _ in 0..COMMANDS_WITHIN {
            let Some(lookup) = lookup.upgrade() else { return };
            let written = std::fs::metadata(&file).and_then(|file| file.modified()).ok();
            if written.is_some()
                && written != read
                && let Ok(text) = std::fs::read_to_string(&file)
                && !text.is_empty()
            {
                lookup.set_written(&text);
                read = written;
            }
            drop(lookup);
            std::thread::sleep(Duration::from_secs(1));
        }
    };
    // Without it the words of the shell stay uncoloured, which is no reason to say anything.
    let _ = std::thread::Builder::new().name("terminal-commands".to_owned()).spawn(work);
}
