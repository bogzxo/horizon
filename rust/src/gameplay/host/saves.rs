//! What a game keeps for the next time it is played: `save("progress", value)` and `load("progress")`.
//!
//! The scripts have it as text in a variable of the prelude, so `load` gives what `save` was given a moment ago, and going
//! back in time takes it along. Here it is read from the disk before the scripts begin, and written down behind the ticks
//! that changed it, by a thread of its own and not more than once a second.

use std::{cell::RefCell, path::PathBuf};

use hidl_runtime::bindings::{Bindings, Error};
use serde_json::value::RawValue;
use web_time::Instant;

use super::*;
use crate::desktop::{PlatformError, PlatformStorage};

/// How long several `save` in a row become one write.
const TOGETHER: Duration = Duration::from_secs(1);
/// How long a program that ends waits for the disk, if nobody told the game that it ends.
const LAST: Duration = Duration::from_secs(1);
const FILE: &str = "save.json";
/// What only the prelude calls.
pub(super) const NAMES: [&str; 2] = ["__saves", "__check_saved"];

/// Each name with its value as JSON.
type Kept = BTreeMap<String, String>;

thread_local! {
    /// What the prelude takes when it begins.
    static BEGINS_WITH: RefCell<Kept> = const { RefCell::new(Kept::new()) };
}

/// The file in which the game of this `project.hor` keeps what a player has reached. Its folder is the `save_folder`
/// there, or is named after the game and who made it, so another version of the game finds it again.
pub fn save_file(manifest: &str) -> Result<PathBuf, PlatformError> {
    let source = Module { path: "project.hor", source: manifest };
    let folder = match hidl_compiler::packages::parse_manifest(source) {
        Ok(manifest) => match manifest.save_folder {
            Some(folder) => folder,
            None => folder_name(&manifest.name, manifest.author.as_deref().unwrap_or_default()),
        },
        Err(_) => folder_name("", ""),
    };
    Ok(PlatformStorage::data(&folder)?.join(FILE))
}

/// A name that every system takes for a folder.
fn folder_name(game: &str, maker: &str) -> String {
    let clean = |text: &str| -> String {
        let plain = |c: char| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c };
        let text: String = text.chars().map(plain).take(60).collect();
        text.trim_matches([' ', '.']).to_owned()
    };
    match (clean(game), clean(maker)) {
        // Some names, such as `con`, are none on Windows.
        (game, maker) if maker.is_empty() => format!("{} (game)", if game.is_empty() { "HIDL" } else { &game }),
        (game, maker) => format!("{game} ({maker})"),
    }
}

/// Installs what the prelude needs before it begins.
pub(super) fn install(vm: &mut Vm, kept: Kept) -> Result<(), GameplayError> {
    BEGINS_WITH.set(kept);
    let bindings = vm.bindings_mut();
    let begins = bindings.install_query(NAMES[0], &[], "dynamic", |heap, _| {
        let map = heap.alloc_map()?;
        for (name, text) in BEGINS_WITH.take() {
            heap.map_insert(map, &name, Value::Text(text.as_str().into()))?;
        }
        Ok(Value::Map(map))
    });
    let checked = bindings.install_stateless_effect(NAMES[1], &[("value", "dynamic")], "dynamic", check);
    begins.and(checked).map_err(|error| GameplayError::Script(format!("save: {error:?}")))
}

/// Whether the value is one that can be written down. An entity is known by what the host said of its object.
fn check(_: &Bindings, heap: &Heap, args: &[Value]) -> Result<Value, Error> {
    let mut left: Vec<Value> = args.to_vec();
    let mut seen: Vec<Value> = vec![];
    let no = |what: &str| {
        let rule = "it keeps numbers, texts, lists, maps and structs";
        Err(Error::Failed(format!("save can't keep {what}, {rule}")))
    };
    while let Some(value) = left.pop() {
        match &value {
            Value::Object(object) => {
                let fields = heap.object(*object)?;
                if fields.closed().is_some() {
                    return no("an entity or a part of one");
                }
                if seen.contains(&value) {
                    continue;
                }
                left.extend(fields.iter().map(|(_, value)| value.clone()));
            }
            Value::Map(map) => {
                if seen.contains(&value) {
                    continue;
                }
                left.extend(heap.map(*map)?.iter().map(|(_, value)| value.clone()));
            }
            Value::List(list) | Value::Tuple(list) => {
                if seen.contains(&value) {
                    continue;
                }
                left.extend(heap.list(*list)?.iter().cloned());
            }
            Value::Closure(_) => return no("a function"),
            Value::Coroutine(_) | Value::Task(_) => return no("a task"),
            _ => continue,
        }
        seen.push(value);
    }
    Ok(Value::Null)
}

/// Where it stands on the disk.
#[derive(Default)]
pub(super) struct Saves {
    /// None is for a game that forgets everything when it ends.
    path: Option<PathBuf>,
    /// Whether the scripts have something that isn't on its way to the disk yet.
    changed: bool,
    written: Option<Instant>,
    writer: Writer,
    /// Nothing more goes to the disk.
    is_held: bool,
}

impl Saves {
    /// Reads what is there. The second value is what the player has to know, if something is wrong with it.
    pub fn open(path: Option<PathBuf>) -> (Self, Kept, Option<String>) {
        let saves = |path| Self { path, ..Self::default() };
        let Some(path) = path else { return (saves(None), Kept::new(), None) };
        if !PlatformStorage::exists(&path) {
            return (saves(Some(path)), Kept::new(), None);
        }
        let bytes = match PlatformStorage::current().read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                let problem = format!("The game's save can't be read, so nothing is saved this time. {error}");
                return (saves(None), Kept::new(), Some(problem));
            }
        };
        let text = std::str::from_utf8(&bytes).ok();
        let kept = text.and_then(|text| serde_json::from_str::<BTreeMap<String, Box<RawValue>>>(text).ok());
        if let Some(kept) = kept {
            let kept = kept.into_iter().map(|(name, value)| (name, value.get().to_owned())).collect();
            return (saves(Some(path)), kept, None);
        }
        let aside = (1..).map(|i| path.with_file_name(format!("save.damaged-{i}.json")));
        let aside = aside.into_iter().find(|aside| !PlatformStorage::exists(aside)).unwrap_or_default();
        match PlatformStorage::write_bytes(&aside, &bytes).and_then(|()| PlatformStorage::delete(&path)) {
            Ok(()) => {
                let problem = format!("The game's save is damaged. It is now {}, and the game begins without it.", aside.display());
                (saves(Some(path)), Kept::new(), Some(problem))
            }
            Err(error) => {
                let problem = format!("The game's save is damaged, and nothing is saved this time to leave it as it is. {error}");
                (saves(None), Kept::new(), Some(problem))
            }
        }
    }
}

/// Something else that a game keeps in the folder of its save, if there is one.
pub(super) fn read_beside(save: Option<&PathBuf>, file: &str) -> Option<String> {
    let path = save?.with_file_name(file);
    let bytes = PlatformStorage::exists(&path).then(|| PlatformStorage::current().read(&path).ok()).flatten()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

impl Saves {
    /// Writes nothing from now on. Whether that is new.
    pub fn hold(&mut self) -> bool {
        self.path.is_some() && !std::mem::replace(&mut self.is_held, true)
    }

    pub fn keep_beside(&mut self, file: &str, text: String) {
        if let Some(path) = self.path.as_ref().filter(|_| !self.is_held) {
            self.writer.write(path.with_file_name(file), text);
        }
    }
}

impl GameplayHost {
    /// Whether the game writes no saves any more, because a state was loaded.
    pub fn holds_saves(&self) -> bool {
        self.saves.is_held
    }

    /// Notes whether a script saved something, and writes it down if the last time is long enough ago.
    pub(super) fn hear_saves(&mut self) -> Result<(), Trap> {
        let changed = self.globals.asked.saves_changed;
        if *self.vm.global(changed)? == Value::Bool(true) {
            self.vm.set_global(changed, Value::Bool(false))?;
            // Whoever looks at what was writes nothing.
            self.saves.changed |= !self.is_quiet();
        }
        for problem in self.saves.writer.problems() {
            self.say(problem);
        }
        if self.saves.changed && self.saves.written.is_none_or(|at| at.elapsed() >= TOGETHER) {
            self.write_saves()?;
        }
        Ok(())
    }

    fn write_saves(&mut self) -> Result<(), Trap> {
        self.saves.changed = false;
        let Some(path) = self.saves.path.as_ref().filter(|_| !self.saves.is_held) else { return Ok(()) };
        let Value::Map(saves) = *self.vm.global(self.globals.asked.saves)? else { return Ok(()) };
        let mut text = String::from("{");
        for (name, value) in self.vm.heap().map(saves)?.iter() {
            let Value::Text(value) = value else { continue };
            text.push_str(if text.len() > 1 { ",\n" } else { "\n" });
            text.push_str(&serde_json::Value::from(name.as_str()).to_string());
            text.push_str(": ");
            text.push_str(value.as_str());
        }
        text.push_str("\n}\n");
        self.saves.writer.write(path.clone(), text);
        self.saves.written = Some(Instant::now());
        Ok(())
    }

    /// Writes down what was saved up to now, without waiting for it.
    pub(super) fn write_open_saves(&mut self) -> Result<(), Trap> {
        if self.saves.changed { self.write_saves() } else { Ok(()) }
    }

    /// Writes down what is still open and waits for it, at most until `end`.
    pub(super) fn finish_saves(&mut self, end: Instant) {
        self.saves.written = None;
        let _ = self.hear_saves();
        self.saves.writer.wait(end);
        for problem in self.saves.writer.problems() {
            self.say(problem);
        }
    }
}

impl Drop for GameplayHost {
    fn drop(&mut self) {
        if self.saves.path.is_some() {
            self.finish_saves(Instant::now() + LAST);
        }
    }
}

fn write(path: &std::path::Path, text: &str) -> Option<String> {
    let done = PlatformStorage::write_string(path, text);
    done.err().map(|error| format!("The game could not be saved. {error}"))
}

/// Writes on a thread of its own, so that no picture waits for the disk.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Writer {
    thread: Option<(std::sync::mpsc::Sender<(PathBuf, String)>, std::sync::mpsc::Receiver<Option<String>>)>,
    open: usize,
    problems: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Writer {
    fn write(&mut self, path: PathBuf, text: String) {
        let (orders, _) = self.thread.get_or_insert_with(|| {
            let (orders, todo) = std::sync::mpsc::channel::<(PathBuf, String)>();
            let (done, answers) = std::sync::mpsc::channel();
            let work = move || {
                for (path, text) in todo {
                    if done.send(write(&path, &text)).is_err() {
                        break;
                    }
                }
            };
            // Without a thread the orders have no receiver, and `write` below does it here.
            drop(std::thread::Builder::new().name("saves".into()).spawn(work));
            (orders, answers)
        });
        match orders.send((path, text)) {
            Ok(()) => self.open += 1,
            Err(std::sync::mpsc::SendError((path, text))) => self.problems.extend(write(&path, &text)),
        }
    }

    fn wait(&mut self, end: Instant) {
        while self.open > 0 {
            let Some((_, answers)) = &self.thread else { return };
            let Ok(answer) = answers.recv_timeout(end.saturating_duration_since(Instant::now())) else { return };
            self.open -= 1;
            self.problems.extend(answer);
        }
    }

    fn problems(&mut self) -> Vec<String> {
        if self.open > 0 && let Some((_, answers)) = &self.thread {
            for answer in answers.try_iter() {
                self.open -= 1;
                self.problems.extend(answer);
            }
        }
        std::mem::take(&mut self.problems)
    }
}

/// A browser keeps it in its own storage, which only the page's thread can reach and which is quick.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct Writer(Vec<String>);

#[cfg(target_arch = "wasm32")]
impl Writer {
    fn write(&mut self, path: PathBuf, text: String) {
        self.0.extend(write(&path, &text));
    }

    fn wait(&mut self, _: Instant) {}

    fn problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_named_after_the_game_and_its_maker() {
        for (manifest, name) in [
            ("name: \"Coin Run\",\n    authors: \"Ann Lee\"", "Coin Run (Ann Lee)"),
            ("name: \"A\", authors: [\"Ann\", \"Bo\"]", "A (Ann)"),
            ("name: \"A\"", "A (game)"),
            // What the first one kept is found again under another name and another maker.
            ("name: \"Gold Run\", authors: \"Bo\", save_folder: \"Coin Run (Ann Lee)\"", "Coin Run (Ann Lee)"),
        ] {
            let manifest = format!("project {{ {manifest}, namespace: A, version: 1.0.0 }}");
            let file = save_file(&manifest).unwrap();
            assert_eq!(file, PlatformStorage::data(name).unwrap().join(FILE), "{manifest}");
        }
        assert_eq!(folder_name("Coin Run", "Ann Lee"), "Coin Run (Ann Lee)");
        assert_eq!(folder_name("Who: me?", ""), "Who_ me_ (game)");
        assert_eq!(folder_name("..", ""), "HIDL (game)");
        assert_eq!(folder_name("a/../b.", "x."), "a_.._b (x)");
    }
}
