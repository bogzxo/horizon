//! The command line of the editor tools example: which files to open and, only when the user names
//! them, which language server and debug adapter may be started (by a key, never at launch).

use std::path::PathBuf;

use super::launch::{AdapterLaunch, ServerLaunch, join_command_line, split_command_line};

/// What the user chose to run.
#[derive(Debug, Default)]
pub struct Options {
    /// The workspace folder the language server is started in.
    pub root: PathBuf,
    /// Files to open, in order. Two scratch buffers are used when there are none.
    pub files: Vec<PathBuf>,
    /// What the language server dialog starts from. Nothing is started by it being here.
    pub server: ServerLaunch,
    /// What the debugger dialog starts from.
    pub adapter: AdapterLaunch,
    /// What F2 renames the name at the caret to.
    pub rename_to: Option<String>,
    /// Closes itself after this many seconds (for a quick look at the window).
    pub quit_after: f32,
}

impl Default for ServerLaunch {
    fn default() -> Self {
        Self {
            name: String::new(),
            command_line: String::new(),
            language_id: "plaintext".to_owned(),
            extensions: String::new(),
            root: String::new(),
        }
    }
}

impl Default for AdapterLaunch {
    fn default() -> Self {
        Self {
            command_line: String::new(),
            kind: "coreclr".to_owned(),
            program: String::new(),
            program_arguments: String::new(),
            working_directory: String::new(),
            attach_process: String::new(),
        }
    }
}

pub const USAGE: &str = "\
editor_tools [options] [files...]

  --root DIR            workspace folder (default: the current folder)
  --lsp PROGRAM         language server the dialog starts from (nothing is started by it)
  --lsp-arg ARG         an argument for it, repeat for more; {root} is the folder
  --lsp-language ID     the language id of the files (default: plaintext)
  --lsp-extensions EXT  the files it lints, like \".rs .toml\"
  --dap PROGRAM         debug adapter the dialog starts from
  --dap-arg ARG         an argument for it, repeat for more
  --dap-kind KIND       coreclr (default), debugpy or lldb-dap
  --program PATH        the program to debug
  --program-arg ARG     an argument for that program, repeat for more
  --attach PID          the process the dialog attaches to instead of launching the program
  --rename NAME         what F2 renames the name at the caret to
  --quit-after SECS     close after a while

A server or an adapter starts only from its dialog: Ctrl+Shift+L (language server) or F5
(debugger), where every field can be edited. Programs are started directly, never by a shell.

keys: Ctrl+Alt+U workspace undo | Ctrl+Alt+R workspace redo
      Ctrl+Space complete | F1 hover | F12 definition | Shift+F12 references | Ctrl+. code actions
      F8/Shift+F8 cycle references | Ctrl+F8 search references | Alt+1..9 choose action | Alt+F format | F2 rename | Ctrl+S save
      Ctrl+Shift+L server dialog | Ctrl+Shift+R restart server | Ctrl+Shift+K stop server
      F9 breakpoint | F5 start/continue | F10 over | F11 in | Shift+F11 out | Shift+F5 stop
      Ctrl+Shift+F5 relaunch | Ctrl+PageDown next file | Esc cancels requests or the dialog";

/// Reads the command line. `args` is what follows the program name; `path` is what the command line
/// names for the folder when `--root` is not given.
pub fn parse(
    args: impl IntoIterator<Item = String>,
    current_dir: PathBuf,
) -> Result<Options, String> {
    let mut options = Options {
        root: current_dir,
        ..Options::default()
    };
    let mut lsp_command: Option<String> = None;
    let mut lsp_arguments: Vec<String> = Vec::new();
    let mut dap_command: Option<String> = None;
    let mut dap_arguments: Vec<String> = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match arg.as_str() {
            "--root" => options.root = PathBuf::from(value("--root")?),
            "--lsp" => lsp_command = Some(value("--lsp")?),
            "--lsp-arg" => lsp_arguments.push(value("--lsp-arg")?),
            "--lsp-language" => options.server.language_id = value("--lsp-language")?,
            "--lsp-extensions" => options.server.extensions = value("--lsp-extensions")?,
            "--dap" => dap_command = Some(value("--dap")?),
            "--dap-arg" => dap_arguments.push(value("--dap-arg")?),
            "--dap-kind" => options.adapter.kind = value("--dap-kind")?,
            "--program" => options.adapter.program = value("--program")?,
            "--program-arg" => {
                let more = value("--program-arg")?;
                let mut kept = split_command_line(&options.adapter.program_arguments)
                    .map_err(|error| error.to_string())?;
                kept.push(more);
                options.adapter.program_arguments = join_command_line(&kept);
            }
            "--attach" => options.adapter.attach_process = value("--attach")?,
            "--rename" => options.rename_to = Some(value("--rename")?),
            "--quit-after" => {
                options.quit_after = value("--quit-after")?
                    .parse::<f32>()
                    .map_err(|_| "--quit-after needs a number".to_owned())?
                    .max(0.0)
            }
            "--help" | "-h" => return Err(USAGE.to_owned()),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            file => options.files.push(PathBuf::from(file)),
        }
    }
    let root = options.root.to_string_lossy().into_owned();
    let language_id = std::mem::take(&mut options.server.language_id);
    let extensions = std::mem::take(&mut options.server.extensions);
    options.server = match lsp_command {
        Some(command) => ServerLaunch::from_command(&command, &lsp_arguments, &language_id, &root),
        None => ServerLaunch {
            language_id,
            root: root.clone(),
            ..ServerLaunch::default()
        },
    };
    options.server.extensions = extensions;
    options.server.root = root.clone();
    let mut words = Vec::new();
    words.extend(dap_command);
    words.extend(dap_arguments);
    options.adapter.command_line = join_command_line(&words);
    options.adapter.working_directory = root;
    Ok(options)
}
