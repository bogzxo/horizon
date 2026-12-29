//! A debugger on the bridge of a real `horizon-player`, in 2D and in 3D. The game stops in the middle of ticks,
//! answers meanwhile, and prints the same as a game nobody looked into.
#![cfg(all(feature = "scripting", feature = "nanite", feature = "tools"))]

use std::{
    fs,
    io::{BufRead, BufReader, Read},
    net::{Shutdown, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use horizon::bridge::{self, BridgeConnection, BridgeControlAction, BridgeMessage, MemoryLink};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

const SCRIPT: &str = r#"var total: int = 0;
func note(n: int): int {
    total = (total * 31 + n) % 1000003;
    total
}
behaviour Faller(weight: int = 3) {
    var ticks: int = 0;
    on ready {
        await 5fr;
        println($"waited {this.ticks}");
        await 0.25s;
        println($"slept {this.ticks}");
    }
    on fixed_tick(dt) {
        this.ticks += 1;
        note(this.ticks * this.weight);
    }
    on tick(dt) {
        println($"{this.ticks} {total} {me.position.y}");
    }
}
"#;
const PROJECT: &str = "project { name: \"Test\", namespace: Test, version: 0.1.0, typing: loose }";
const FLAT: &str = r#"scene 2d
settings { gravity: (0, -980), tick_rate: 60 }
entity Stone { position: (0, 60), Faller faller {}, RigidBody2D body { kind: dynamic }, Collider2D box { size: (16, 16) } }
"#;
const SPACE: &str = r#"scene 3d
settings { tick_rate: 60 }
entity Stone { position: (0, 60, 0), Faller faller {}, RigidBody3D body {}, Collider3D hull {} }
"#;

fn project(name: &str, scene: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("horizon-player-debugger-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (path, text) in [("project.hor", PROJECT), ("scripts/Faller.hor", SCRIPT), ("scenes/Main.scene.hor", scene)] {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), text).unwrap();
    }
    root
}
fn player(root: &Path, more: &[&str]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_horizon-player"));
    command.arg("--project").arg(root).args(["--scene", "scenes/Main.scene.hor"]).args(more);
    command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}
/// What the scripts printed, without what the player says itself.
fn printed(mut child: Child) -> Vec<String> {
    let mut text = String::new();
    child.stdout.take().unwrap().read_to_string(&mut text).unwrap();
    assert!(child.wait().unwrap().success(), "{text}");
    let of_scripts = |l: &&str| l.starts_with(|c: char| c.is_ascii_digit()) || l.starts_with("waited") || l.starts_with("slept");
    text.lines().filter(of_scripts).map(str::to_owned).collect()
}

struct Editor {
    link: MemoryLink,
    /// The debugger that speaks, of those that follow each other on the link.
    session: u64,
    seq: u64,
    root: PathBuf,
    said: Vec<Json>,
    other: Vec<BridgeMessage>,
}
impl Editor {
    fn read(&mut self) {
        while let Some(message) = self.link.try_read_message().unwrap() {
            match bridge::debug::packet(&message) {
                Some(packet) => self.said.push(packet.clone()),
                None => self.other.push(message),
            }
        }
    }
    fn wait<T>(&mut self, what: &str, mut found: impl FnMut(&mut Self) -> Option<T>) -> T {
        let begun = Instant::now();
        loop {
            self.read();
            if let Some(found) = found(self) {
                return found;
            }
            assert!(begun.elapsed() < Duration::from_secs(60), "no {what} in {:?}", self.said);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn send(&mut self, command: &str, arguments: Json) -> u64 {
        self.seq += 1;
        let (seq, session) = (self.seq, self.session);
        let message = json!({"type":"request","seq":seq,"command":command,"arguments":arguments,"session":session});
        self.link.send(&bridge::debug::message(message)).unwrap();
        seq
    }
    fn ask(&mut self, command: &str, arguments: Json) -> Json {
        let seq = self.send(command, arguments);
        let answer = self.wait(command, |editor| {
            editor.said.iter().find(|m| m["type"] == "response" && m["request_seq"] == seq).cloned()
        });
        assert_eq!(answer["success"], true, "{answer}");
        answer["body"].clone()
    }
    fn breakpoint(&mut self, line: &str, condition: &str) -> u64 {
        let line = 1 + SCRIPT.lines().position(|l| l.contains(line)).unwrap() as u64;
        let source = json!({"path": self.root.canonicalize().unwrap().join("scripts/Faller.hor")});
        let body = self.ask("setBreakpoints", json!({"source":source,"breakpoints":[{"line":line,"condition":condition}]}));
        assert_eq!(body["breakpoints"][0]["verified"], true, "{body}");
        line
    }
    /// Waits for the next stop, and says why it stopped and where.
    fn stop(&mut self) -> (String, u64) {
        self.wait("stop", |editor| {
            let at = editor.said.iter().position(|m| m["event"] == "stopped")?;
            let body = editor.said.remove(at)["body"].clone();
            Some((body["reason"].as_str()?.to_owned(), body["hidl"]["line"].as_u64()?))
        })
    }
    fn value(&mut self, expression: &str) -> String {
        let trace = self.ask("stackTrace", json!({"threadId":1}));
        let frame = trace["stackFrames"][0]["id"].clone();
        let body = self.ask("evaluate", json!({"expression":expression,"frameId":frame}));
        body["result"].as_str().unwrap().to_owned()
    }
    fn is_paused(&mut self) -> bool {
        self.other.clear();
        // Asking for a time scale of one changes nothing.
        let message = BridgeMessage::Control { action: BridgeControlAction::TimeScale, value: Some(json!(1.0)) };
        self.link.send(&message).unwrap();
        self.wait("state", |editor| {
            editor.other.iter().find_map(|m| match m {
                BridgeMessage::State(state) => Some(state.paused),
                _ => None,
            })
        })
    }
}

/// A player that waits for a debugger, and the editor's end of its bridge.
fn debugged(root: &Path) -> (Child, Editor) {
    connected(root, |bridge| player(root, bridge))
}

/// A player and the editor's end of its bridge. `start` starts it with these arguments.
fn connected(root: &Path, start: impl FnOnce(&[&str]) -> Child) -> (Child, Editor) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("tcp:{}", server.local_addr().unwrap());
    let mut child = start(&["--bridge", &endpoint, "--headless-ticks", "4000000000", "--wait-for-debugger"]);
    // A player that ends before it calls, as on a computer without memory left, would be waited for without an end.
    server.set_nonblocking(true).unwrap();
    let begun = Instant::now();
    let stream = loop {
        match server.accept() {
            Ok((stream, _)) => break stream,
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock, "{e}"),
        }
        let ended = child.try_wait().unwrap();
        if ended.is_some() || begun.elapsed() > Duration::from_secs(60) {
            // Nobody ends it otherwise, and it would keep its file from the next build.
            let _ = child.kill();
            panic!("the player doesn't call, {ended:?}");
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    stream.set_nonblocking(false).unwrap();
    let end = stream.try_clone().unwrap();
    let connection = BridgeConnection::from_halves(stream.try_clone().unwrap(), stream)
        .with_closer(move || end.shutdown(Shutdown::Both).unwrap_or_default());
    let link = bridge::spawn_io_pump(connection).unwrap();
    (child, Editor { link, session: 1, seq: 0, root: root.to_owned(), said: vec![], other: vec![] })
}

/// A player that a debugger started, as VS Code does. Every byte of its output belongs to a message.
struct Started {
    child: Child,
    /// None for a debugger that is gone.
    requests: Option<std::process::ChildStdin>,
    answers: BufReader<std::process::ChildStdout>,
    /// What it says about itself, for a test that fails.
    beside: std::thread::JoinHandle<String>,
    seq: u64,
}
impl Started {
    fn new(root: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_horizon-player"));
        command.arg("--project").arg(root).args(["--scene", "scenes/Main.scene.hor", "--headless-ticks", "60", "--dap"]);
        // The engine says more about itself than usual.
        command.env("HORIZON_LOG_LEVEL", "trace");
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let requests = child.stdin.take();
        let answers = BufReader::new(child.stdout.take().unwrap());
        let mut beside = child.stderr.take().unwrap();
        let beside = std::thread::spawn(move || {
            let mut said = vec![];
            let _ = beside.read_to_end(&mut said);
            String::from_utf8_lossy(&said).into_owned()
        });
        Self { child, requests, answers, beside, seq: 0 }
    }
    fn send(&mut self, command: &str, arguments: Json) {
        use std::io::Write;
        self.seq += 1;
        let body = json!({"type":"request","seq":self.seq,"command":command,"arguments":arguments}).to_string();
        // A game that couldn't begin is gone already.
        let _ = write!(self.requests.as_mut().unwrap(), "Content-Length: {}\r\n\r\n{body}", body.len());
    }
    /// The next message, or nothing at the end of the output.
    fn read(&mut self) -> Option<Json> {
        let mut header = String::new();
        if self.answers.read_line(&mut header).unwrap() == 0 {
            return None;
        }
        let length = header.trim().strip_prefix("Content-Length: ");
        let length = length.unwrap_or_else(|| panic!("{header}")).parse().unwrap();
        self.answers.read_line(&mut String::new()).unwrap();
        let mut body = vec![0; length];
        self.answers.read_exact(&mut body).unwrap();
        Some(serde_json::from_slice(&body).unwrap())
    }
}

/// VS Code and others start the game themselves and speak with it over standard input and output.
#[test]
fn a_debugger_can_start_the_game_itself() {
    stops_and_goes_on("own", "this.ticks += 1;", "this.ticks == 7", 1);
}

/// `on tick` runs when the tick is counted already. Neither that one nor the last may count twice or be missing.
#[test]
fn a_stop_in_on_tick_costs_no_tick() {
    stops_and_goes_on("late", "println($\"{this.ticks}", "this.ticks % 53 == 7", 2);
}

/// Stops `expected` times at the line with `code` and goes on, and the game has exactly the ticks it was started for.
fn stops_and_goes_on(name: &str, code: &str, condition: &str, expected: usize) {
    for (kind, scene) in [("flat", FLAT), ("space", SPACE)] {
        let root = project(&format!("{name}-{kind}"), scene);
        let (stops, printed, beside) = plays_to_its_end(&root, SCRIPT, code, condition);
        assert_eq!(stops, expected, "{printed}\n{beside}");
        assert!(printed.contains("waited 5"), "{printed}\n{beside}");
        assert_eq!(ticks_in(&printed), (1..=60).collect::<Vec<_>>(), "{printed}\n{beside}");
        let _ = fs::remove_dir_all(root);
    }
}

/// How often the game stopped at the line with `code`, what its scripts printed and what it said besides.
fn plays_to_its_end(root: &Path, script: &str, code: &str, condition: &str) -> (usize, String, String) {
    let mut game = Started::new(root);
    // However late the debugger speaks, the game has not used up its ticks.
    std::thread::sleep(Duration::from_millis(500));
    let line = 1 + script.lines().position(|l| l.contains(code)).unwrap();
    let path = root.canonicalize().unwrap().join("scripts/Faller.hor");
    game.send("initialize", json!({}));
    game.send("launch", json!({"program": root}));
    game.send("setBreakpoints", json!({"source":{"path":path},"breakpoints":[{"line":line,"condition":condition}]}));
    game.send("configurationDone", json!({}));
    let mut printed = String::new();
    let mut stops = 0;
    loop {
        let message = game.read().expect("the game says when it ends");
        assert_ne!(message["success"], false, "{message}");
        match message["event"].as_str() {
            Some("stopped") => {
                assert_eq!(message["body"]["hidl"]["line"], line, "{message}");
                stops += 1;
                game.send("continue", json!({"threadId":1}));
            }
            Some("output") => printed += message["body"]["output"].as_str().unwrap(),
            Some("exited") => assert_eq!(message["body"]["exitCode"], 0),
            Some("terminated") => break,
            _ => {}
        }
    }
    // It is the last word.
    assert_eq!(game.read(), None);
    assert!(game.child.wait().unwrap().success());
    (stops, printed, game.beside.join().unwrap())
}

fn ticks_in(printed: &str) -> Vec<u32> {
    printed.lines().filter_map(|line| line.split(' ').next()?.parse().ok()).collect()
}

/// A tick that ends the game or the scene is the last one also when a debugger stopped in it.
#[test]
fn no_tick_follows_a_stop_in_the_last_one() {
    const LAST: &str = r#"behaviour Faller(weight: int = 3) {
    var ticks: int = 0;
    on tick(dt) {
        this.ticks += 1;
        println($"{this.ticks}");
        if (this.ticks == 7) { WHAT; }
    }
}
"#;
    for (kind, scene) in [("flat", FLAT), ("space", SPACE)] {
        for (name, what) in [("quit", "quit()"), ("change", "change_scene(scenes.Main)")] {
            let root = project(&format!("last-{name}-{kind}"), scene);
            let script = LAST.replace("WHAT", what);
            fs::write(root.join("scripts/Faller.hor"), &script).unwrap();
            let (stops, printed, beside) = plays_to_its_end(&root, &script, "println(", "this.ticks == 7");
            let ticks = ticks_in(&printed);
            assert_eq!(ticks[..7], [1, 2, 3, 4, 5, 6, 7], "{printed}\n{beside}");
            match name {
                "quit" => assert_eq!((stops, ticks.len()), (1, 7), "{printed}\n{beside}"),
                // The scene begins again until the 60 ticks are over.
                _ => assert!(stops > 1 && ticks.windows(2).all(|two| two[1] == two[0] % 7 + 1), "{printed}\n{beside}"),
            }
            let _ = fs::remove_dir_all(root);
        }
    }
}

/// Turns in which the game stands still for its debugger are no ticks. So it has to go on by itself when there is nobody any
/// more who could let it go, and all 60 ticks run then.
#[test]
fn a_game_does_not_wait_for_a_debugger_that_is_gone() {
    // One that says nothing, one that goes before it said anything, and one that goes while a script is stopped.
    let ends = ["silent", "gone", "gone-later"].map(|case| {
        std::thread::spawn(move || {
            let root = project(case, FLAT);
            let mut game = Started::new(&root);
            if case == "gone-later" {
                let line = 1 + SCRIPT.lines().position(|l| l.contains("this.ticks += 1;")).unwrap();
                let path = root.canonicalize().unwrap().join("scripts/Faller.hor");
                game.send("initialize", json!({}));
                game.send("launch", json!({"program": root}));
                game.send("setBreakpoints", json!({"source":{"path":path},"breakpoints":[{"line":line}]}));
                game.send("configurationDone", json!({}));
                while game.read().expect("a stop")["event"] != "stopped" {}
            }
            if case != "silent" {
                game.requests = None;
            }
            let begun = Instant::now();
            while game.child.try_wait().unwrap().is_none() {
                if begun.elapsed() > Duration::from_secs(60) {
                    game.child.kill().unwrap();
                    panic!("{case} still waits");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let mut printed = String::new();
            // A game whose debugger is gone may be ended before its last word.
            while let Some(message) = game.read() {
                printed += message["body"]["output"].as_str().unwrap_or_default();
            }
            let beside = game.beside.join().unwrap();
            assert!(printed.contains("\n60 "), "{case}: {printed}\n{beside}");
            let told = printed.contains("no debugger connected within 10 s");
            assert_eq!(told, case == "silent", "{printed}\n{beside}");
            let _ = fs::remove_dir_all(root);
        })
    });
    ends.into_iter().for_each(|end| end.join().unwrap());
}

/// The debugger is there before the game is read.
#[test]
fn a_debugger_hears_why_a_game_can_not_begin() {
    let root = project("broken", FLAT);
    fs::remove_file(root.join("scenes/Main.scene.hor")).unwrap();
    let mut game = Started::new(&root);
    game.send("initialize", json!({}));
    let mut said = vec![];
    while let Some(message) = game.read() {
        said.push(message);
    }
    let event = |name: &str| said.iter().find(|m| m["event"] == name);
    let why = event("output").expect("why it ended")["body"]["output"].as_str().unwrap();
    assert!(why.contains("Main.scene.hor"), "{why}");
    assert_eq!(event("exited").unwrap()["body"]["exitCode"], 1);
    assert_eq!(said.last().unwrap()["event"], "terminated");
    assert!(!game.child.wait().unwrap().success());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_stopped_player_answers_and_goes_on_where_it_was() {
    for (name, scene) in [("flat", FLAT), ("space", SPACE)] {
        let root = project(name, scene);
        let was = printed(player(&root, &["--headless-ticks", "60"]));
        assert_eq!(was.len(), 62, "{was:?}");

        let (child, mut editor) = debugged(&root);
        editor.ask("initialize", json!({}));
        editor.ask("attach", json!({}));
        // The first tick of all, which waited for this.
        let count = editor.breakpoint("this.ticks += 1;", "this.ticks == 0");
        editor.ask("configurationDone", json!({}));
        assert_eq!(editor.stop(), ("breakpoint".into(), count));
        assert_eq!(editor.value("this.weight"), "3");
        assert!(editor.is_paused());

        // Into a function in the half before the world's step, and out of it.
        editor.ask("next", json!({"threadId":1}));
        assert_eq!(editor.stop(), ("step".into(), count + 1));
        editor.ask("stepIn", json!({"threadId":1}));
        assert_eq!(editor.stop(), ("step".into(), 3));
        assert_eq!(editor.value("n"), "3");

        // In the half after it, and in a routine that waited.
        let print = editor.breakpoint("{total} {me.position.y}", "this.ticks == 7 || this.ticks == 20");
        for ticks in ["7", "20"] {
            editor.ask("continue", json!({"threadId":1}));
            assert_eq!(editor.stop(), ("breakpoint".into(), print));
            assert_eq!(editor.value("this.ticks"), ticks);
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(editor.value("this.ticks"), ticks);
        }
        // The first time the timer runs out after the last stop is in the past or still to come.
        if was.iter().position(|l| l.starts_with("slept")) > was.iter().position(|l| l.starts_with("20 ")) {
            let slept = editor.breakpoint("slept", "true");
            editor.ask("continue", json!({"threadId":1}));
            assert_eq!(editor.stop(), ("breakpoint".into(), slept));
        }

        // Paused in the middle of anything, then left alone. The game stands still while the place is set, or it
        // would be past it.
        editor.breakpoint("this.ticks += 1;", "this.ticks == 59");
        editor.ask("continue", json!({"threadId":1}));
        editor.stop();
        editor.ask("disconnect", json!({}));
        assert!(!editor.is_paused());
        editor.link.send(&BridgeMessage::Control { action: BridgeControlAction::Stop, value: None }).unwrap();
        let is = printed(child);
        assert!(is.len() >= was.len());
        assert_eq!(is[..was.len()], was[..], "{name}");
        let _ = fs::remove_dir_all(root);
    }
}

/// Taken off and put on again at once, over and over, while the game runs and while it stands still.
#[test]
fn a_debugger_that_comes_back_at_once_keeps_its_breakpoints() {
    let root = project("again", FLAT);
    let (mut child, mut editor) = debugged(&root);
    let mut out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    let source = json!({"path": root.canonicalize().unwrap().join("scripts/Faller.hor")});
    let line = |text: &str| 1 + SCRIPT.lines().position(|l| l.contains(text)).unwrap() as u64;
    let lines = [line("this.ticks += 1;"), line("{total} {me.position.y}")];
    for round in 1..60u64 {
        editor.session = round;
        let line = lines[round as usize % 2];
        editor.send("initialize", json!({}));
        if round % 3 == 0 {
            // The last word of the one before, too late.
            editor.session = round - 1;
            editor.send("disconnect", json!({}));
            editor.session = round;
        }
        editor.send("attach", json!({}));
        editor.send("setBreakpoints", json!({"source":source,"breakpoints":[{"line":line}]}));
        editor.send("configurationDone", json!({}));
        let stop = editor.wait("stop", |editor| {
            let mine = |m: &&Json| m["event"] == "stopped" && m["session"] == round;
            editor.said.iter().find(mine).cloned()
        });
        assert_eq!(stop["body"]["hidl"]["line"], line);
        if round % 4 < 2 {
            editor.send("setBreakpoints", json!({"source":source,"breakpoints":[]}));
            editor.send("continue", json!({"threadId":1}));
        }
        if round % 3 != 2 {
            editor.send("disconnect", json!({}));
        }
        editor.said.clear();
    }
    child.kill().unwrap();
    child.wait().unwrap();
    reader.join().unwrap().unwrap();
    let _ = fs::remove_dir_all(root);
}

fn first_line(child: &mut Child) -> String {
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    if line.is_empty() {
        child.stderr.take().unwrap().read_to_string(&mut line).unwrap();
    }
    line
}

/// An editor that never says where to stop. It can still come later.
#[test]
fn a_player_waits_for_its_debugger_no_longer_than_ten_seconds() {
    let root = project("late", FLAT);
    let begun = Instant::now();
    let (mut child, mut editor) = debugged(&root);
    editor.ask("initialize", json!({}));
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert!(line.starts_with("1 3 "), "{line}");
    let waited = begun.elapsed().as_secs_f32();
    assert!((9.9..40.0).contains(&waited), "{waited}");
    // What it prints has to go somewhere.
    let reader = std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));

    editor.ask("attach", json!({}));
    let count = editor.breakpoint("this.ticks += 1;", "true");
    editor.ask("configurationDone", json!({}));
    assert_eq!(editor.stop(), ("breakpoint".into(), count));
    assert!(editor.is_paused());
    child.kill().unwrap();
    child.wait().unwrap();
    reader.join().unwrap().unwrap();
    let mut said = String::new();
    child.stderr.take().unwrap().read_to_string(&mut said).unwrap();
    assert_eq!(said.matches("no debugger connected within 10 s").count(), 1, "{said}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_player_is_let_go_when_its_editor_is_gone() {
    // While it still loads, and while it waits.
    for waits in [false, true] {
        let root = project("gone", FLAT);
        let (mut child, mut editor) = debugged(&root);
        if waits {
            editor.is_paused();
        }
        editor.link.close();
        let line = first_line(&mut child);
        assert!(line.starts_with("1 3 "), "{line}");
        child.kill().unwrap();
        child.wait().unwrap();
        let _ = fs::remove_dir_all(root);
    }
}

/// The files of a project in one, as a published game has them.
fn packed(root: &Path) -> PathBuf {
    let manifest = json!({"name": "Test", "entry_scene": "scenes/Main.scene.hor"}).to_string();
    let read = |path: &str| fs::read(root.join(path)).unwrap();
    let mut entries: Vec<_> = ["project.hor", "scenes/Main.scene.hor", "scripts/Faller.hor"].map(|path| (path.to_owned(), read(path))).into();
    entries.insert(0, (format!("{}manifest.json", horizon::gameplay::META), manifest.into_bytes()));
    let mut offset = 12 + entries.iter().map(|(name, _)| 50 + name.len() as u64).sum::<u64>();
    let mut pack = b"HZPAK001".to_vec();
    pack.extend((entries.len() as u32).to_le_bytes());
    for (name, bytes) in &entries {
        pack.extend((name.len() as u16).to_le_bytes());
        pack.extend(offset.to_le_bytes());
        pack.extend((bytes.len() as u64).to_le_bytes());
        pack.extend(Sha256::digest(bytes));
        pack.extend(name.as_bytes());
        offset += bytes.len() as u64;
    }
    entries.iter().for_each(|(_, bytes)| pack.extend(bytes));
    let path = root.join("game.hpak");
    fs::write(&path, pack).unwrap();
    path
}

/// Nobody can go back in a game that players start, so it doesn't pay for it. It keeps what happens as soon as somebody looks into it,
/// although its project says nothing about it.
#[test]
fn a_published_game_records_only_for_a_debugger() {
    let root = project("published", FLAT);
    let pack = packed(&root);
    let (mut child, mut editor) = connected(&root, |bridge| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_horizon-player"));
        command.arg("--pack").arg(&pack).args(bridge).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    });
    editor.link.send(&BridgeMessage::TimeTravel { op: "status".into(), args: json!({}) }).unwrap();
    let history = editor.wait("state of the history", |editor| {
        editor.other.iter().find_map(|message| match message {
            BridgeMessage::TimeTravelState { ok: true, state, .. } if state["history"].is_object() => Some(state["history"].clone()),
            _ => None,
        })
    });
    assert_eq!((history["seconds"].as_f64(), history["limitBytes"].as_u64()), (Some(30.0), Some(256 << 20)), "{history}");
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&root);
}

/// The editor lies in front of its game, or somebody has minimized it, and still sees its variables, steps through a script and gets
/// an answer when it asks for a frame.
#[cfg(windows)]
#[test]
fn a_minimized_game_answers_its_editor() {
    let root = project("minimized", FLAT);
    let (mut child, mut editor) = connected(&root, |bridge| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_horizon-player"));
        command.arg("--project").arg(&root).args(["--scene", "scenes/Main.scene.hor"]).args([bridge[0], bridge[1], bridge[4]]);
        command.env("HORIZON_WINDOW", "background").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    });
    editor.ask("initialize", json!({}));
    editor.ask("attach", json!({}));
    editor.ask("configurationDone", json!({}));
    // The window appears with its first frame.
    let minimize = format!(
        r#"Add-Type -Name W -Namespace T -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int n); [DllImport("user32.dll")] public static extern bool IsIconic(System.IntPtr h);'
        foreach ($i in 1..300) {{
            $h = (Get-Process -Id {}).MainWindowHandle
            if ($h -ne 0) {{ [void][T.W]::ShowWindow($h, 7); if ([T.W]::IsIconic($h)) {{ exit 0 }} }}
            Start-Sleep -Milliseconds 100
        }}
        exit 1"#,
        child.id()
    );
    let minimized = Command::new("powershell").args(["-NoProfile", "-Command", &minimize]).status().unwrap();
    assert!(minimized.success(), "the window isn't minimized");
    // What the game still sent while it was seen.
    std::thread::sleep(Duration::from_millis(500));
    editor.read();

    let count = editor.breakpoint("this.ticks += 1;", "true");
    assert_eq!(editor.stop(), ("breakpoint".into(), count));
    assert_eq!(editor.value("this.weight"), "3");
    editor.ask("next", json!({"threadId":1}));
    assert_eq!(editor.stop(), ("step".into(), count + 1));
    let ticks: u64 = editor.value("this.ticks").parse().unwrap();
    editor.ask("continue", json!({"threadId":1}));
    assert_eq!(editor.stop(), ("breakpoint".into(), count));
    assert_eq!(editor.value("this.ticks"), ticks.to_string());
    editor.ask("disconnect", json!({}));

    let film = bridge::drive::Film { folder: root.join("film").display().to_string(), size: [64, 64], ..Default::default() };
    let run = bridge::drive::Run { film: Some(film), ..Default::default() };
    editor.link.send(&BridgeMessage::Drive { request_id: 7, what: bridge::drive::Drive::Run(run) }).unwrap();
    let answer = editor.wait("answer about a frame", |editor| {
        editor.other.iter().find_map(|message| match message {
            BridgeMessage::Driven(driven) if driven.request_id == 7 => Some(driven.result.clone()),
            _ => None,
        })
    });
    assert!(format!("{answer:?}").contains("covered or minimized"), "{answer:?}");

    // It also ends when it is told to.
    editor.link.send(&BridgeMessage::Control { action: BridgeControlAction::Stop, value: None }).unwrap();
    let begun = Instant::now();
    let ended = loop {
        if let Some(ended) = child.try_wait().unwrap() {
            break Some(ended);
        }
        if begun.elapsed() > Duration::from_secs(20) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(ended.is_some_and(|ended| ended.success()), "{ended:?}");
    let _ = fs::remove_dir_all(&root);
}
