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

const SCRIPT: &str = r#"var total: int = 0;
func note(n: int): int {
    total = (total * 31 + n) % 1000003;
    total
}
behaviour Faller(weight: int = 3) {
    var ticks: int = 0;
    on ready {
        await wait(5fr);
        println($"waited {this.ticks}");
        await wait(0.25s);
        println($"slept {this.ticks}");
    }
    on fixed_tick(dt) {
        this.ticks += 1;
        note(this.ticks * this.weight);
    }
    on tick(dt) {
        println($"{this.ticks} {total} {me.at.y}");
    }
}
"#;
const FLAT: &str = r#"scene 2d
settings { gravity: (0, -980), tick_rate: 60 }
entity Stone { at: (0, 60), Faller faller {}, RigidBody2D body { kind: dynamic }, Collider2D box { size: (16, 16) } }
"#;
const SPACE: &str = r#"scene 3d
settings { tick_rate: 60 }
entity Stone { at: (0, 60, 0), Faller faller {}, RigidBody3D body {}, Collider3D hull {} }
"#;

fn project(name: &str, scene: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("horizon-player-debugger-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (path, text) in [("project.hor", "project { }"), ("scripts/Faller.hor", SCRIPT), ("scenes/Main.scene.hor", scene)] {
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
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("tcp:{}", server.local_addr().unwrap());
    let child = player(root, &["--bridge", &endpoint, "--headless-ticks", "4000000000", "--wait-for-debugger"]);
    let stream = server.accept().unwrap().0;
    let end = stream.try_clone().unwrap();
    let connection = BridgeConnection::from_halves(stream.try_clone().unwrap(), stream)
        .with_closer(move || end.shutdown(Shutdown::Both).unwrap_or_default());
    let link = bridge::spawn_io_pump(connection).unwrap();
    (child, Editor { link, session: 1, seq: 0, root: root.to_owned(), said: vec![], other: vec![] })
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
        let print = editor.breakpoint("{total} {me.at.y}", "this.ticks == 7 || this.ticks == 20");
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
    let lines = [line("this.ticks += 1;"), line("{total} {me.at.y}")];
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
    assert_eq!(said.matches("no debugger came within 10 s").count(), 1, "{said}");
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
