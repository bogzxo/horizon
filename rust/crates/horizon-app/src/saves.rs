//! Scripts and layouts that are saved while the window is open.
//!
//! One thread hears of what is saved, another one compiles, and the program goes on meanwhile. What came out takes the place of what
//! runs while the program waits. The window stays, and so does all that is in it.
use hidl_cli::running::{self, Running};
use hidl_runtime::vm::Vm;
use hidl_runtime::vm::reload::Prepared;
use hidl_syntax::files::is_left_out;
use horizon::WakeHandle;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread::Builder;
use std::time::{Duration, Instant};

/// An editor may write a file in several steps. It is read when nothing has changed for this long.
const QUIET: Duration = Duration::from_millis(50);
/// Something that never stops writing doesn't hold back the rest for longer than this.
const AT_MOST: Duration = Duration::from_secs(1);
/// Scripts may be nested deeply.
const STACK: usize = 16 << 20;

enum News {
    Saved,
    Made(Result<Prepared, String>),
}

/// What [`Saves::go_on`] did.
pub enum Done {
    /// The new program runs. These objects didn't get all of what is new in their classes.
    Taken(Vec<String>),
    /// The old one goes on.
    Refused(String),
}

pub struct Saves {
    running: Arc<Running>,
    news: Receiver<News>,
    tell: Teller,
    is_compiling: bool,
    /// Something was saved while the last was compiled.
    is_old: bool,
    /// It stops when it is dropped.
    _watcher: RecommendedWatcher,
}

/// Tells the thread of the window, which may sleep.
#[derive(Clone)]
struct Teller(Sender<News>, Arc<OnceLock<WakeHandle>>);

impl Teller {
    /// False when the window is gone.
    fn tell(&self, news: News) -> bool {
        let is_there = self.0.send(news).is_ok();
        if let Some(wake) = self.1.get() {
            wake.wake();
        }
        is_there
    }
}

impl Saves {
    /// Nothing for a program that was published.
    pub fn of_the_program(wake: Arc<OnceLock<WakeHandle>>) -> Option<Self> {
        let running = Running::now()?;
        let (tell, news) = channel();
        let tell = Teller(tell, wake);
        match watch(running.folder(), tell.clone()) {
            Ok(watcher) => {
                Some(Self { running: Arc::new(running), news, tell, is_compiling: false, is_old: false, _watcher: watcher })
            }
            Err(why) => {
                eprintln!("Can't watch the project folder, so saved files aren't reloaded: {why}");
                None
            }
        }
    }

    /// Takes what is ready. The machine has nothing to do right now, and `let_go` drops all functions that the window holds, since
    /// they may be others in the new program.
    pub fn go_on(&mut self, vm: &mut Vm, let_go: impl FnOnce()) -> Option<Done> {
        let mut made = None;
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Saved => self.is_old = true,
                News::Made(program) => {
                    self.is_compiling = false;
                    made = Some(program);
                }
            }
        }
        let done = match made {
            // Another one comes at once.
            Some(Err(_)) if self.is_old => None,
            Some(Err(why)) => Some(Done::Refused(why)),
            Some(Ok(program)) => {
                let_go();
                Some(match running::take(vm, program) {
                    Ok(missed) => Done::Taken(missed),
                    Err(why) => Done::Refused(why),
                })
            }
            None => None,
        };
        if self.is_old && !self.is_compiling {
            (self.is_old, self.is_compiling) = (false, true);
            let (running, tell, replacing) = (self.running.clone(), self.tell.clone(), vm.replacing());
            let work = move || drop(tell.tell(News::Made(running.compile(&replacing))));
            if let Err(why) = Builder::new().name("Reload".into()).stack_size(STACK).spawn(work) {
                self.is_compiling = false;
                return Some(Done::Refused(format!("Can't start a thread: {why}")));
            }
        }
        done
    }
}

fn watch(folder: &Path, tell: Teller) -> Result<RecommendedWatcher, Box<dyn std::error::Error>> {
    let folder = std::path::absolute(folder)?;
    let (told, changes) = channel();
    let mut watcher = notify::recommended_watcher(told)?;
    watcher.watch(&folder, RecursiveMode::Recursive)?;
    let listen = move || while next(&folder, &changes) && tell.tell(News::Saved) {};
    Builder::new().name("Saved files".into()).spawn(listen)?;
    Ok(watcher)
}

/// Waits until scripts or layouts of the program have changed. False when nobody tells of changes any more.
fn next(folder: &Path, changes: &Receiver<notify::Result<Event>>) -> bool {
    let mut began: Option<Instant> = None;
    loop {
        let event = match began {
            None => changes.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(began) => changes.recv_timeout(QUIET.min(AT_MOST.saturating_sub(began.elapsed()))),
        };
        let is_ours = match event {
            Ok(Ok(event)) if matches!(event.kind, EventKind::Access(_)) => false,
            Ok(Ok(event)) => event.need_rescan() || event.paths.iter().any(|path| is_ours(folder, path)),
            Ok(Err(why)) => {
                eprintln!("A saved file may not be reloaded: {why}");
                false
            }
            Err(RecvTimeoutError::Timeout) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
        };
        if is_ours {
            began.get_or_insert_with(Instant::now);
        }
    }
}

fn is_ours(folder: &Path, path: &Path) -> bool {
    let Some(path) = path.strip_prefix(folder).ok().and_then(Path::to_str) else { return false };
    let is_kept = !path.split(['/', '\\']).any(is_left_out);
    is_kept && path.ends_with(".hor") && !path.ends_with("project.lock.hor")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_program_is_made_of_counts() {
        let folder = Path::new("C:/apps/notes");
        for (path, is) in [
            ("C:/apps/notes/scripts/Main.hor", true),
            ("C:/apps/notes/layouts/main.layout.hor", true),
            ("C:/apps/notes/notes.json", false),
            ("C:/apps/notes/.hex/state.hor", false),
            ("C:/apps/notes/target/Main.hor", false),
            ("C:/apps/notes/project.lock.hor", false),
            ("C:/apps/other/Main.hor", false),
        ] {
            assert_eq!(is_ours(folder, Path::new(path)), is, "{path}");
        }
    }

    #[test]
    fn a_file_that_is_written_in_steps_is_told_of_once() {
        let folder = std::env::temp_dir().join(format!("hidl saves {}", std::process::id()));
        std::fs::create_dir_all(folder.join("scripts")).unwrap();
        let (tell, news) = channel();
        let watcher = watch(&folder, Teller(tell, Arc::default())).unwrap();
        for text in ["func", "func main()", "func main() { }"] {
            std::fs::write(folder.join("scripts/Main.hor"), text).unwrap();
        }
        assert!(matches!(news.recv_timeout(Duration::from_secs(10)), Ok(News::Saved)));
        assert!(news.recv_timeout(Duration::from_millis(400)).is_err());
        drop(watcher);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
