use std::ffi::OsStr;
use std::io::{self, BufReader};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// The start of a program that works without being seen. A program for the console gets a console of its own
/// on Windows when the one that starts it has none, and that window flashes up over whatever is in front.
/// Only what is meant to open a window is started in another way.
#[must_use]
pub fn hidden(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// A spawned stdio process for LSP/DAP servers.
pub struct StdioProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
}

impl StdioProcess {
    pub fn spawn(program: &str, args: &[&str]) -> io::Result<Self> {
        let mut command = hidden(program);
        command.args(args);
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::inherit());
        Self::spawn_command(command)
    }

    pub fn spawn_command(mut command: Command) -> io::Result<Self> {
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped());
        // Stderr is left as configured by caller.
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().map(BufReader::new);
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    pub fn child(&self) -> &Child {
        &self.child
    }

    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<BufReader<ChildStdout>> {
        self.stdout.take()
    }

    pub fn take_stdio(&mut self) -> Option<(BufReader<ChildStdout>, ChildStdin)> {
        match (self.stdout.take(), self.stdin.take()) {
            (Some(out), Some(input)) => Some((out, input)),
            (out, input_) => {
                self.stdout = out;
                self.stdin = input_;
                None
            }
        }
    }

    pub fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    pub fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        self.child.wait()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn sources(folder: &Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(folder).expect("the folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }

    #[test]
    fn no_program_is_started_with_a_console_window_of_its_own() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for name in ["horizon-tooling", "horizon-terminal", "horizon-ui"] {
            sources(&crates.join(name).join("src"), &mut files);
        }
        assert!(files.len() > 50, "{} files", files.len());
        // Put together so that this line isn't found.
        let start = ["Command", "::new("].concat();
        let around: Vec<_> = files
            .iter()
            .flat_map(|file| {
                let text = std::fs::read_to_string(file).expect("the source");
                let text = text.replace('\r', "");
                let used = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
                used.lines()
                    .filter(|line| line.contains(&start))
                    .map(|line| format!("{}: {}", file.display(), line.trim()))
                    .collect::<Vec<_>>()
            })
            .collect();
        let hidden = format!("process.rs: let mut command = {start}program);");
        assert!(
            around.len() == 1 && around[0].ends_with(&hidden),
            "use process::hidden for these: {around:#?}"
        );
    }
}
