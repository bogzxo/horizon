//! `--watch`: scripts and other files of the project that are saved while the game runs come into it. `hidl run` starts a
//! game with it. To the game this is an editor at the other end of its bridge that does nothing but save files.
//!
//! Which files changed is what the system says. What of it are scripts, and what is new in them, is found out by reading
//! all scripts again, so that a new file, one that is gone and one with a new name need nothing of their own.

use hidl_compiler::packages::files::is_left_out;
use horizon::{
    bridge::{BridgeMessage, MemoryLink, json::json},
    gameplay::{DirFiles, ScriptProject},
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    thread::Builder,
    time::{Duration, Instant},
};

/// An editor may write a file in several steps. It is read when nothing has changed for this long.
const QUIET: Duration = Duration::from_millis(50);
/// Something that never stops writing doesn't hold back the rest for longer than this.
const AT_MOST: Duration = Duration::from_secs(1);

/// The game's end of the link. This comes before anything of the game is read, so that nothing that is saved in between
/// is missed.
pub fn link(root: &Path) -> Result<MemoryLink, Box<dyn std::error::Error>> {
    let (told, changes) = channel();
    let mut watcher = notify::recommended_watcher(told)?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    let files = DirFiles(root.to_owned());
    let known = scripts(&ScriptProject::scan(&files));
    let (game, editor) = MemoryLink::pair();
    let answers = editor.clone();
    Builder::new().name("saved files".into()).spawn(move || Saved { files, known, editor }.pass_on(&watcher, &changes))?;
    Builder::new().name("answers about saved files".into()).spawn(move || tell(answers))?;
    Ok(game)
}

/// The texts of the scripts by their paths.
type Scripts = BTreeMap<String, String>;

fn scripts(project: &ScriptProject) -> Scripts {
    project.scripts.iter().map(|script| (script.path.clone(), script.text.clone())).collect()
}

struct Saved {
    files: DirFiles,
    /// The scripts as the game has got them, or has refused them.
    known: Scripts,
    editor: MemoryLink,
}

impl Saved {
    /// Until the game ends. `_watcher` stops when it is dropped.
    fn pass_on(mut self, _watcher: &RecommendedWatcher, changes: &Receiver<notify::Result<notify::Event>>) {
        while let Some(paths) = self.next(changes) {
            if self.pass(&paths).is_err() {
                return;
            }
        }
    }

    /// The files that changed, by their paths from the project's folder. Nothing when nobody tells of changes any more.
    fn next(&self, changes: &Receiver<notify::Result<notify::Event>>) -> Option<BTreeSet<String>> {
        let mut paths = BTreeSet::new();
        let mut began: Option<Instant> = None;
        loop {
            let event = match began {
                None => changes.recv().ok()?,
                Some(began) => match changes.recv_timeout(QUIET.min(AT_MOST.saturating_sub(began.elapsed()))) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => return Some(paths),
                    Err(RecvTimeoutError::Disconnected) => return None,
                },
            };
            // Too much changed at once to be told one by one.
            let mut is_all = false;
            match event {
                Ok(event) if matches!(event.kind, EventKind::Access(_)) => {}
                Ok(event) => {
                    is_all = event.need_rescan();
                    paths.extend(event.paths.iter().filter_map(|path| self.of_the_game(path)));
                }
                Err(why) => eprintln!("horizon-player: a saved file may not come into the game: {why}"),
            }
            if is_all || !paths.is_empty() {
                began.get_or_insert_with(Instant::now);
            }
        }
    }

    /// The path from the project's folder. Nothing for what the game itself writes and what was built.
    fn of_the_game(&self, path: &Path) -> Option<String> {
        let path = path.strip_prefix(&self.files.0).ok()?.to_str()?.replace('\\', "/");
        let is_empty = path.is_empty();
        (!is_empty && !path.split('/').any(is_left_out)).then_some(path)
    }

    /// Gives the game what is new. An error when it has ended.
    fn pass(&mut self, paths: &BTreeSet<String>) -> io::Result<()> {
        let mut now = ScriptProject::scan(&self.files);
        // A program that still writes a file may have locked it, which looks as if the file were gone.
        for _ in 0..20 {
            let is_locked = |path: &String| {
                let is_read = now.scripts.iter().any(|script| script.path == *path) || now.unreadable.contains(path);
                !is_read && self.files.0.join(path).is_file()
            };
            if !self.known.keys().any(is_locked) {
                break;
            }
            std::thread::sleep(QUIET);
            now = ScriptProject::scan(&self.files);
        }
        for path in paths.iter().filter(|path| now.unreadable.contains(path)) {
            eprintln!("{path} isn't reloaded, it is no text in UTF-8");
        }
        let mut scripts = scripts(&now);
        for path in &now.unreadable {
            if let Some(text) = self.known.get(path) {
                scripts.insert(path.clone(), text.clone());
            }
        }
        let is_new = |(path, text): &(&String, &String)| self.known.get(*path) != Some(*text);
        let new = scripts.iter().filter(is_new).map(|(path, text)| json!({ "path": path, "text": text }));
        // A script without a line is as good as none.
        let gone = self.known.keys().filter(|path| !scripts.contains_key(*path)).map(|path| json!({ "path": path, "text": "" }));
        let sources: Vec<_> = new.chain(gone).collect();
        let is_script = |path: &String| {
            scripts.contains_key(path) || self.known.contains_key(path) || now.unreadable.contains(path)
        };
        let others: Vec<_> = paths.iter().filter(|path| !is_script(path) && self.files.0.join(path).is_file()).collect();
        for path in others {
            if path == "project.hor" {
                eprintln!("project.hor counts from the next start");
                continue;
            }
            self.send(&BridgeMessage::ReloadAsset { path: path.clone(), request_id: None })?;
            if path.ends_with(".scene.hor") {
                eprintln!("{path} is shown when the game goes to this scene again");
            } else if path.ends_with(".prefab.hor") {
                eprintln!("{path} counts for what is spawned from now on");
            }
        }
        if !sources.is_empty() {
            self.send(&BridgeMessage::TimeTravel { op: "reload_scripts".into(), args: json!({ "sources": sources }) })?;
        }
        self.known = scripts;
        Ok(())
    }

    fn send(&mut self, message: &BridgeMessage) -> io::Result<()> {
        self.editor.send(message).map_err(io::Error::other)
    }
}

/// Says how it went, beside what the game prints.
fn tell(mut answers: MemoryLink) {
    let mut last = None;
    loop {
        if !answers.wait_readable(Duration::from_millis(100)) {
            last = None;
            continue;
        }
        match answers.try_read_message() {
            Ok(Some(message)) => {
                let Some(line) = line(message) else { continue };
                // Scripts that were saved one after the other and compiled together have an answer each.
                if last.as_ref() != Some(&line) {
                    eprintln!("{line}");
                }
                last = Some(line);
            }
            Ok(None) if !answers.is_closed() => {}
            _ => return,
        }
    }
}

fn line(answer: BridgeMessage) -> Option<String> {
    match answer {
        BridgeMessage::ReloadResult(done) if done.kind == "scripts" => {
            let what = match &done.paths[..] {
                [path] => path.clone(),
                [first, second] => format!("{first} and {second}"),
                paths => format!("{} scripts", paths.len()),
            };
            Some(match (done.ok, done.error) {
                (true, None) => format!("Reloaded {what}"),
                (true, Some(why)) => format!("Reloaded {what}, but {why}"),
                (false, why) => {
                    format!("Not reloaded, {}\nThe game goes on with the scripts it has", why.unwrap_or_default())
                }
            })
        }
        BridgeMessage::TimeTravelState { ok: false, error, .. } => {
            Some(format!("Not reloaded, {}", error.unwrap_or_default()))
        }
        _ => None,
    }
}
