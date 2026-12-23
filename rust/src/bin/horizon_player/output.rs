//! Where a published game writes on Windows. It's a program without a console, so that a double click opens
//! nothing but the game. Hex and tests read its output through pipes, a terminal it was started from shows it, and
//! without either it goes to a file of the user's. A file without the last line `horizon-player: ended` is one of a crash.

use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::io::{AsRawHandle, IntoRawHandle},
    path::{Path, PathBuf},
};

use win32console::{
    console::{HandleType, WinConsole},
    structs::handle::Handle,
};

/// The process that started this one, for `AttachConsole`.
const PARENT: u32 = u32::MAX;

/// Where the output goes.
#[derive(Default)]
pub struct Output {
    pub log: Option<PathBuf>,
    /// Nobody sees it, so a reason to end needs a window. Also where not even a file could be made.
    pub unseen: bool,
}

/// Gives the program its output. Before anything is printed.
pub fn open() -> Output {
    let mut wanted = vec![];
    if io::stdout().as_raw_handle().is_null() {
        wanted.push(HandleType::Output);
    }
    if io::stderr().as_raw_handle().is_null() {
        wanted.push(HandleType::Error);
    }
    if wanted.is_empty() {
        return Output::default();
    }
    if WinConsole::attach_console(PARENT).is_ok() {
        if let Ok(screen) = OpenOptions::new().read(true).write(true).open("CONOUT$") {
            give(wanted, screen);
        }
        return Output::default();
    }
    let folder = horizon::desktop::PlatformPaths::cache("Horizon").ok();
    Output { log: folder.and_then(|folder| write_to(&folder.join("logs"), wanted)), unseen: true }
}

fn write_to(folder: &Path, wanted: Vec<HandleType>) -> Option<PathBuf> {
    let game = std::env::current_exe().ok()?.file_stem()?.to_string_lossy().into_owned();
    let (path, file) = new_log(folder, &game).ok()?;
    give(wanted, file);
    Some(path)
}

/// The file stays open until the program ends.
fn give(wanted: Vec<HandleType>, file: File) {
    let handle = file.into_raw_handle();
    for which in wanted {
        let _ = WinConsole::set_std_handle(which, Handle::new(handle.cast()));
    }
}

/// An empty log. The one of the start before is kept beside it, because who looks for the reason of a crash has often
/// started the game again.
fn new_log(folder: &Path, game: &str) -> io::Result<(PathBuf, File)> {
    fs::create_dir_all(folder)?;
    let path = folder.join(format!("{game}.log"));
    // While the game runs twice, both write into the same file.
    let _ = fs::rename(&path, folder.join(format!("{game}.before.log")));
    Ok((path.clone(), OpenOptions::new().create(true).append(true).open(path)?))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn the_log_of_the_start_before_is_kept() {
        let folder = std::env::temp_dir().join(format!("horizon-player-log-{}", std::process::id()));
        for text in ["one", "two", "three"] {
            let (path, mut file) = new_log(&folder, "Dash").unwrap();
            file.write_all(text.as_bytes()).unwrap();
            assert_eq!(path, folder.join("Dash.log"));
        }
        assert_eq!(fs::read_to_string(folder.join("Dash.log")).unwrap(), "three");
        assert_eq!(fs::read_to_string(folder.join("Dash.before.log")).unwrap(), "two");
        fs::remove_dir_all(folder).unwrap();
    }
}
