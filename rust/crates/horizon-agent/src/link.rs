//! The way between a program that offers the tools and the one that has the project open.
//!
//! It is a pipe of the system that only the same user can open, so nothing listens on the network and no web page gets
//! there. Every question carries a ticket, a secret word from the one who has the project open, who answers nothing without
//! it. Each call has a connection of its own and goes one way at a time: a line with the question, then lines with the
//! answer. An empty line every second says that the answer is still being made, and finds out when nobody waits for it
//! any more.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Name, Stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::Answer;

/// The largest question, a whole new file and more.
const MOST_ASKED: u64 = 16 * 1024 * 1024;
/// The largest answer, several images.
const MOST_ANSWERED: u64 = 64 * 1024 * 1024;
/// How often the one who asks hears that somebody is at work.
const ALIVE: Duration = Duration::from_secs(1);

/// Whether a call is still wanted.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// The same as a flag, for work that knows nothing of calls.
    #[must_use]
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

/// What is asked over the pipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    /// Which project is open there.
    Hello { ticket: String, folder: PathBuf },
    Call { ticket: String, folder: PathBuf, tool: String, arguments: Map<String, Value> },
}

/// What is open at the other end.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The ticket is a good one, and the folder that was asked about is open there. Nothing else is said if not.
    pub open: bool,
    /// The project has a game.
    pub game: bool,
    pub version: String,
    /// The tools that can be called there, by name.
    pub tools: Vec<String>,
    /// What whoever works there should know before they begin.
    #[serde(default)]
    pub about: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Said {
    Hello(Hello),
    Answer(Answer),
}

/// Whoever has the project open.
pub trait Answers: Send + Sync + 'static {
    fn hello(&self, ticket: &str, folder: &Path) -> Hello;
    /// Runs a tool, on a thread of its own. It gives up when `cancel` says so.
    fn call(&self, ticket: &str, tool: &str, arguments: Map<String, Value>, cancel: &Cancel) -> Answer;
}

/// A name nobody else has or can guess.
#[must_use]
pub fn random_word() -> String {
    let mut bytes = [0u8; 16];
    // Without a source of random numbers the system has other troubles. The time and the process still make it one of
    // its own, and the pipe is closed to others in any case.
    if getrandom::fill(&mut bytes).is_err() {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_nanos());
        bytes = (since ^ (u128::from(std::process::id()) << 96)).to_le_bytes();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A new address for [`Link::open`]. On Windows a name, elsewhere a file in a folder of its own in `folder`. Its path is short,
/// because that of a socket has little room.
#[must_use]
pub fn new_address(folder: &Path) -> String {
    let word = random_word();
    if cfg!(windows) { format!("hex-tools-{word}") } else { folder.join(format!("hex-{}", &word[..16])).join("tools").to_string_lossy().into_owned() }
}

#[cfg(windows)]
fn name_of(address: &str) -> io::Result<Name<'_>> {
    address.to_ns_name::<interprocess::local_socket::GenericNamespaced>()
}

#[cfg(not(windows))]
fn name_of(address: &str) -> io::Result<Name<'_>> {
    address.to_fs_name::<interprocess::local_socket::GenericFilePath>()
}

#[cfg(windows)]
fn only_for_me(options: ListenerOptions<'_>) -> io::Result<ListenerOptions<'_>> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    // Everything for the owner of the pipe, nothing for anybody else. What Windows gives without this lets everyone read.
    let rights = widestring::U16CString::from_str("D:P(A;;GA;;;OW)").map_err(io::Error::other)?;
    Ok(options.security_descriptor(SecurityDescriptor::deserialize(&rights)?))
}

/// The folder of a socket is what nobody else can enter, because not every system has rights for the socket itself.
#[cfg(not(windows))]
fn only_for_me(options: ListenerOptions<'_>) -> io::Result<ListenerOptions<'_>> {
    Ok(options)
}

/// Makes the folder for the file of a socket. One that is there already is somebody else's.
fn make_room(address: &str) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(folder) = Path::new(address).parent() {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new().mode(0o700).create(folder)?;
    }
    let _ = address;
    Ok(())
}

fn clear_room(address: &str) {
    if cfg!(unix) && let Some(folder) = Path::new(address).parent() {
        let _ = fs::remove_file(address);
        let _ = fs::remove_dir(folder);
    }
}

/// The end of the pipe where the project is open. It closes when this is dropped.
#[derive(Debug)]
pub struct Link {
    address: String,
    closed: Arc<AtomicBool>,
}

impl Link {
    pub fn open(address: String, answers: Arc<dyn Answers>) -> io::Result<Self> {
        make_room(&address)?;
        let listener = only_for_me(ListenerOptions::new().name(name_of(&address)?))?.create_sync()?;
        let closed = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&closed);
        thread::Builder::new().name("tools-listener".to_owned()).spawn(move || {
            for stream in listener.incoming() {
                if seen.load(Ordering::Relaxed) {
                    break;
                }
                match stream {
                    Ok(stream) => {
                        let answers = Arc::clone(&answers);
                        let _ = thread::Builder::new().name("tools-connection".to_owned()).spawn(move || serve(stream, &answers));
                    }
                    // A caller that is gone before it was heard, or too many at once.
                    Err(_) => thread::sleep(Duration::from_millis(20)),
                }
            }
        })?;
        Ok(Self { address, closed })
    }

    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        // The listener waits for a caller, so it gets one.
        if let Ok(name) = name_of(&self.address) {
            let _ = Stream::connect(name);
        }
        clear_room(&self.address);
    }
}

fn read_line(stream: &mut BufReader<Stream>, most: u64) -> io::Result<String> {
    let mut line = String::new();
    let read = stream.take(most).read_line(&mut line)?;
    if read == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if !line.ends_with('\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "too long, or cut off"));
    }
    Ok(line)
}

fn write_line(stream: &mut BufReader<Stream>, said: &Said) -> io::Result<()> {
    let mut line = serde_json::to_string(said)?;
    line.push('\n');
    stream.get_mut().write_all(line.as_bytes())
}

fn serve(stream: Stream, answers: &Arc<dyn Answers>) {
    let mut stream = BufReader::new(stream);
    let Ok(line) = read_line(&mut stream, MOST_ASKED) else {
        return;
    };
    let (ticket, tool, arguments) = match serde_json::from_str(&line) {
        Ok(Asked::Hello { ticket, folder }) => {
            let _ = write_line(&mut stream, &Said::Hello(answers.hello(&ticket, &folder)));
            return;
        }
        Ok(Asked::Call { ticket, folder, tool, arguments }) => {
            if !answers.hello(&ticket, &folder).open {
                let why = format!("This program may no longer use the tools of Hex, or {} isn't open there any more.", folder.display());
                let _ = write_line(&mut stream, &Said::Answer(Answer::error(why)));
                return;
            }
            (ticket, tool, arguments)
        }
        Err(error) => {
            let _ = write_line(&mut stream, &Said::Answer(Answer::error(format!("This isn't a call: {error}"))));
            return;
        }
    };
    let (send, made) = mpsc::channel();
    let cancel = Cancel::default();
    let (answers, wanted) = (Arc::clone(answers), cancel.clone());
    let worker = thread::Builder::new().name(format!("tool-{tool}"));
    let _ = worker.spawn(move || send.send(answers.call(&ticket, &tool, arguments, &wanted)));
    loop {
        let answer = match made.recv_timeout(ALIVE) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => {
                if stream.get_mut().write_all(b"\n").is_err() {
                    cancel.stop();
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => Answer::error("The tool broke off. That is a fault of Hex, the project is unchanged by it."),
        };
        let _ = write_line(&mut stream, &Said::Answer(answer));
        return;
    }
}

fn ask(address: &str, asked: &Asked, cancel: &Cancel) -> io::Result<Said> {
    let mut stream = BufReader::new(Stream::connect(name_of(address)?)?);
    let mut line = serde_json::to_string(asked)?;
    line.push('\n');
    stream.get_mut().write_all(line.as_bytes())?;
    loop {
        // Leaving closes the pipe, and the other end hears of it within a second.
        if cancel.is_stopped() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let line = read_line(&mut stream, MOST_ANSWERED)?;
        if !line.trim().is_empty() {
            return Ok(serde_json::from_str(&line)?);
        }
    }
}

/// What is open at an address. An error when nobody is there.
pub fn hello(address: &str, ticket: &str, folder: &Path) -> io::Result<Hello> {
    let asked = Asked::Hello { ticket: ticket.to_owned(), folder: folder.to_path_buf() };
    match ask(address, &asked, &Cancel::default())? {
        Said::Hello(hello) => Ok(hello),
        Said::Answer(answer) => Err(io::Error::other(answer.said())),
    }
}

/// Runs a tool where the project is open.
pub fn call(address: &str, ticket: &str, folder: &Path, tool: &str, arguments: Map<String, Value>, cancel: &Cancel) -> io::Result<Answer> {
    let asked = Asked::Call { ticket: ticket.to_owned(), folder: folder.to_path_buf(), tool: tool.to_owned(), arguments };
    match ask(address, &asked, cancel)? {
        Said::Answer(answer) => Ok(answer),
        Said::Hello(_) => Err(io::Error::other("it answered something else")),
    }
}

/// Where a program that has a project open can be asked, and with which ticket, for one that was started elsewhere. A file in
/// the folder of the user's own data, which only that user can read. It goes when this is dropped, and its ticket is worth
/// nothing once the other end has forgotten it.
#[derive(Debug)]
pub struct Door {
    file: PathBuf,
}

/// What a [`Door`] leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub address: String,
    pub ticket: String,
    pub hello: Hello,
}

/// Writes a file that only this user can read. On Windows the folder of the user's data sees to that.
fn write_for_me(file: &Path, text: &str) -> io::Result<()> {
    let _ = fs::remove_file(file);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(text.as_bytes())
}

/// A file that is still incomplete after this time was left by a crash.
const FOR_WRITING: Duration = Duration::from_secs(60);

/// Whether an address belongs to a program that has ended.
fn nobody_is_there(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
}

impl Door {
    /// Writes down address and ticket, in place of those that this process wrote before.
    pub fn open(folder: &Path, address: &str, ticket: &str) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let file = folder.join(format!("{}.door", std::process::id()));
        write_for_me(&file, &format!("{address}\n{ticket}\n"))?;
        Ok(Self { file })
    }

    /// All files of that kind in `folder`.
    fn all_in(folder: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().filter_map(|entry| Some(entry.ok()?.path())).collect();
        files.retain(|file| file.extension().is_some_and(|extension| extension == "door"));
        files.sort();
        files
    }

    /// Takes away what programs left in `folder` that ended without closing, such as in a crash. One that still runs keeps its
    /// file. It belongs before the first [`Door::open`] of a program.
    pub fn clear(folder: &Path) {
        for file in Self::all_in(folder) {
            let text = fs::read_to_string(&file).unwrap_or_default();
            let is_left = match text.trim_end().split_once('\n') {
                Some((address, _)) => name_of(address).and_then(Stream::connect).is_err_and(|error| nobody_is_there(&error)),
                // Somebody may be writing it just now.
                None => fs::metadata(&file).and_then(|about| about.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > FOR_WRITING)),
            };
            if is_left {
                let _ = fs::remove_file(&file);
            }
        }
    }

    /// The program that has `project` open. Files that a crash left behind go.
    #[must_use]
    pub fn find(folder: &Path, project: &Path) -> Option<Found> {
        Self::all_in(folder).into_iter().find_map(|file| {
            let text = fs::read_to_string(&file).ok()?;
            let (address, ticket) = text.trim_end().split_once('\n')?;
            match hello(address, ticket, project) {
                Ok(hello) => hello.open.then(|| Found { address: address.to_owned(), ticket: ticket.to_owned(), hello }),
                Err(error) => {
                    if nobody_is_there(&error) {
                        let _ = fs::remove_file(&file);
                    }
                    None
                }
            }
        })
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const TICKET: &str = "t";

    struct Echo(PathBuf);

    impl Answers for Echo {
        fn hello(&self, ticket: &str, folder: &Path) -> Hello {
            Hello { open: ticket == TICKET && folder == self.0, game: true, version: "1".to_owned(), tools: vec!["echo".to_owned()], about: String::new() }
        }

        fn call(&self, ticket: &str, tool: &str, arguments: Map<String, Value>, cancel: &Cancel) -> Answer {
            let _ = fs::write(self.0.join("called"), tool);
            match tool {
                "wait" => {
                    let until = Instant::now() + Duration::from_secs(20);
                    while !cancel.is_stopped() && Instant::now() < until {
                        thread::sleep(Duration::from_millis(10));
                    }
                    let _ = fs::write(self.0.join("stopped"), cancel.is_stopped().to_string());
                    Answer::text("waited")
                }
                "break" => panic!("a fault in a tool"),
                _ => Answer::text(format!("{tool} {ticket} {}", Value::Object(arguments))),
            }
        }
    }

    fn link() -> (tempfile::TempDir, Link) {
        let folder = tempfile::tempdir().expect("a folder");
        let link = Link::open(new_address(folder.path()), Arc::new(Echo(folder.path().to_path_buf()))).expect("it listens");
        (folder, link)
    }

    #[test]
    fn a_call_comes_back_with_its_answer_and_several_go_at_once() {
        let (folder, link) = link();
        let one = |number: usize| {
            let mut arguments = Map::new();
            arguments.insert("text".to_owned(), Value::String("é\n".repeat(number * 20_000)));
            let answer = call(link.address(), TICKET, folder.path(), "echo", arguments, &Cancel::default()).expect("an answer");
            assert!(answer.said().starts_with("echo t "), "{number}");
        };
        thread::scope(|scope| (0..6).for_each(|number| drop(scope.spawn(move || one(number)))));
        let elsewhere = call(link.address(), TICKET, Path::new("elsewhere"), "echo", Map::new(), &Cancel::default()).expect("an answer");
        assert!(elsewhere.failed && elsewhere.said().contains("isn't open"));
    }

    #[test]
    fn a_tool_hears_when_nobody_waits_any_more_and_a_broken_one_says_so() {
        let (folder, link) = link();
        let cancel = Cancel::default();
        let stop = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            stop.stop();
        });
        assert!(call(link.address(), TICKET, folder.path(), "wait", Map::new(), &cancel).is_err());
        let until = Instant::now() + Duration::from_secs(10);
        // The file is there before the word in it.
        let said = || fs::read_to_string(folder.path().join("stopped")).unwrap_or_default();
        while said().is_empty() && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(said(), "true");
        let broken = call(link.address(), TICKET, folder.path(), "break", Map::new(), &Cancel::default()).expect("an answer");
        assert!(broken.failed);
    }

    #[test]
    fn a_program_from_elsewhere_finds_the_one_that_has_the_project() {
        let (folder, link) = link();
        let doors = folder.path().join("doors");
        fs::create_dir_all(&doors).expect("a folder");
        fs::write(doors.join("1.door"), format!("{}\n{TICKET}\n", new_address(folder.path()))).expect("written");
        assert!(Door::open(&doors, link.address(), "guessed").is_ok_and(|_guessed| Door::find(&doors, folder.path()).is_none()));
        fs::write(doors.join("1.door"), format!("{}\n{TICKET}\n", new_address(folder.path()))).expect("written");
        let door = Door::open(&doors, link.address(), TICKET).expect("written");
        let found = Door::find(&doors, folder.path()).expect("it is found");
        assert!(found.address == link.address() && found.ticket == TICKET && found.hello.game);
        assert!(!doors.join("1.door").exists(), "what a crash left goes");
        assert!(Door::find(&doors, Path::new("elsewhere")).is_none());
        drop(door);
        assert!(Door::find(&doors, folder.path()).is_none());
        let address = link.address().to_owned();
        drop(link);
        thread::sleep(Duration::from_millis(200));
        assert!(super::hello(&address, TICKET, folder.path()).is_err(), "nobody listens any more");
    }

    #[test]
    fn what_a_crash_left_goes_and_what_still_runs_stays() {
        let (folder, link) = link();
        let doors = folder.path().join("doors");
        Door::clear(&doors);
        let gone = new_address(folder.path());
        // Forgotten, it stays on the disk as after a crash.
        std::mem::forget(Door::open(&doors, &gone, TICKET).expect("written"));
        for (name, text) in [("1.door", format!("{gone}\n{TICKET}\n")), ("2.door", format!("{}\n{TICKET}\n", link.address())), ("3.door", "cut".to_owned()), ("4.door", "cut".to_owned()), ("other.txt", String::new())] {
            fs::write(doors.join(name), text).expect("written");
        }
        let old = std::time::SystemTime::now() - 2 * FOR_WRITING;
        fs::File::options().write(true).open(doors.join("4.door")).and_then(|file| file.set_modified(old)).expect("an older file");
        Door::clear(&doors);
        let mut left: Vec<String> = fs::read_dir(&doors).expect("the folder").map(|entry| entry.expect("a file").file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["2.door", "3.door", "other.txt"]);
        assert!(hello(link.address(), TICKET, folder.path()).expect("an answer").open, "it was only knocked at");
    }

    /// What somebody writes into the pipe by hand, and what comes back.
    fn says(link: &Link, text: &str) -> String {
        let mut stream = BufReader::new(Stream::connect(name_of(link.address()).expect("a name")).expect("it listens"));
        stream.get_mut().write_all(text.as_bytes()).expect("written");
        let mut answer = String::new();
        // One that hangs up at once has said nothing.
        let _ = stream.read_line(&mut answer);
        answer
    }

    #[test]
    fn without_the_right_ticket_nothing_is_said_and_nothing_runs() {
        let (folder, link) = link();
        assert_ne!(random_word(), random_word());
        assert!(!hello(link.address(), "guessed", folder.path()).expect("an answer").open);
        let refused = call(link.address(), "guessed", folder.path(), "echo", Map::new(), &Cancel::default()).expect("an answer");
        assert!(refused.failed && refused.said().contains("may no longer use"), "{}", refused.said());
        let asked = serde_json::json!({ "call": { "folder": folder.path(), "tool": "echo", "arguments": {} } });
        assert!(says(&link, &format!("{asked}\n")).contains("This isn't a call"), "one without a ticket");
        assert!(!folder.path().join("called").exists());
        assert!(!call(link.address(), TICKET, folder.path(), "echo", Map::new(), &Cancel::default()).expect("an answer").failed);
        assert!(folder.path().join("called").exists());
    }

    /// A browser can't open a pipe. If something passed its request on all the same, nothing would come of it.
    #[test]
    fn a_request_of_a_web_page_is_no_call() {
        let (folder, link) = link();
        let body = serde_json::json!({ "call": { "ticket": TICKET, "folder": folder.path(), "tool": "echo", "arguments": {} } });
        for first in ["POST /mcp HTTP/1.1", "OPTIONS /mcp HTTP/1.1", "GET / HTTP/1.1"] {
            let request = format!("{first}\r\nHost: 127.0.0.1\r\nOrigin: https://example.com\r\nContent-Type: application/json\r\n\r\n{body}\n");
            assert!(says(&link, &request).contains("This isn't a call"), "{first}");
        }
        thread::sleep(Duration::from_millis(200));
        assert!(!folder.path().join("called").exists());
    }

    /// The rights on the pipe as the system gives them out: one line, for the owner.
    #[cfg(windows)]
    #[test]
    fn only_the_same_user_can_open_it() {
        let (_folder, link) = link();
        let script = "$pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', $env:PIPE, 'InOut'); $pipe.Connect(20000); $pipe.GetAccessControl().GetSecurityDescriptorSddlForm('Access')";
        let asked = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]).env("PIPE", link.address()).output().expect("it runs");
        let rights = String::from_utf8_lossy(&asked.stdout).trim().to_owned();
        assert!(rights.starts_with("D:P(A;;") && rights.matches('(').count() == 1, "{rights:?} {}", String::from_utf8_lossy(&asked.stderr));
        assert!(rights.ends_with(";;;OW)") || rights.ends_with(";;;S-1-3-4)"), "{rights}");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_same_user_can_open_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let (folder, link) = link();
        let others = |file: &Path| fs::metadata(file).expect("it is there").permissions().mode() & 0o077;
        // The socket itself has the rights that the umask leaves. Nobody else gets to it through its folder.
        assert_eq!(others(Path::new(link.address()).parent().expect("a folder of its own")), 0);
        let _door = Door::open(folder.path(), link.address(), TICKET).expect("written");
        assert_eq!(others(&folder.path().join(format!("{}.door", std::process::id()))), 0);
    }
}
