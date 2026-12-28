//! A game that is connected to a server, and goes back in time meanwhile.
#![cfg(feature = "network")]

use std::{
    collections::BTreeMap,
    io,
    net::TcpListener,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use horizon::{
    assets2d::{Assets2D, SceneAssets},
    content::{ContentStore, MemorySource},
    gameplay::{GameplayHost, ProjectFiles, ScriptProject, TickInput},
    hidl::Value,
    scene::{EntityId, World},
};
use serde_json::{Value as Json, json};
use tungstenite::Message;

const DT: f32 = 1.0 / 64.0;
const DT_TIME: Duration = Duration::from_micros(15_625);
/// Longer than any computer needs for this.
const PATIENCE: Duration = Duration::from_secs(20);
const PROJECT: &str = "project { name: \"Test\", namespace: Test, version: 0.1.0, uses: [net] }";
const SCENE: &str = "scene 2d\nentity Probe { Probe probe {} }\n";
const SCRIPT: &str = r#"namespace Test;

behaviour Probe {
    var told: text = "";

    on ready {
        let socket = try await ws.connect("ws://SERVER/meadow") else null;
        if socket == null {
            this.told = "nobody is there";
            return;
        }
        while true {
            let message = await socket.receive();
            if message == null { break; }
            this.told += message.text + " ";
            if message.text == "ask" { socket.send($"answer to {this.told}"); }
        }
        this.told += $"{socket.state}";
    }
}
"#;

struct Files(BTreeMap<String, String>);

impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.get(path).map(|text| text.clone().into_bytes()).ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn host(manifest: &str, script: &str, address: &str) -> Result<(GameplayHost, SceneAssets), String> {
    let files = [
        ("project.hor", manifest.to_owned()),
        ("scripts/Probe.hor", script.replace("SERVER", address)),
        ("scenes/Main.scene.hor", SCENE.to_owned()),
    ];
    let files = Files(files.map(|(path, text)| (path.to_owned(), text)).into());
    let bytes: BTreeMap<_, _> = files.0.iter().map(|(path, text)| (path.clone(), text.clone().into_bytes())).collect();
    let source = MemorySource::from_entries(bytes).unwrap();
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(source))));
    let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
    let host = GameplayHost::for_project(ScriptProject::scan(&files), Some(scope.clone())).map_err(|error| error.to_string())?;
    Ok((host, scope))
}

/// Says to the game what comes through the channel, and passes on what the game says.
fn server() -> (String, Sender<&'static str>, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (says, said) = channel();
    let (tells, heard) = channel();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        let mut socket = tungstenite::accept(stream.try_clone().unwrap()).unwrap();
        loop {
            while let Ok(text) = said.try_recv() {
                socket.send(Message::text::<&'static str>(text)).unwrap();
            }
            let heard = match socket.read() {
                Ok(Message::Text(text)) => text.to_string(),
                Ok(Message::Close(frame)) => format!("goodbye {}", frame.map_or(0, |frame| frame.code.into())),
                Err(tungstenite::Error::Io(why)) if matches!(why.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
                Ok(_) => continue,
                Err(_) => return,
            };
            if tells.send(heard).is_err() {
                return;
            }
        }
    });
    (address, says, heard)
}

struct Game {
    host: GameplayHost,
    world: World,
    probe: EntityId,
}

impl Game {
    fn new(address: &str) -> Self {
        Self::of(SCRIPT, address, 600)
    }
    fn of(script: &str, address: &str, history: usize) -> Self {
        let (mut host, scope) = host(PROJECT, script, address).unwrap_or_else(|error| panic!("{error}"));
        if history > 0 {
            host.record_history(history);
        }
        let mut world = World::new();
        world.resources.insert(scope.clone());
        let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
        let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
        assert!(report.is_clean(), "{report:?}");
        world.initialize_all();
        let probe = world.find("Probe").unwrap();
        let mut game = Self { host, world, probe };
        // The first tick makes what the scripts have on the entities.
        game.step();
        game
    }
    fn step(&mut self) {
        self.host.step(&mut self.world, DT, &TickInput::default()).unwrap_or_else(|error| panic!("{error}"));
        self.world.update(DT);
    }
    fn told(&self) -> String {
        match self.host.script_field(self.probe, "probe", "told") {
            Some(Value::String(text)) => text,
            other => panic!("{other:?}"),
        }
    }
    #[track_caller]
    fn until(&mut self, told: &str) {
        let begin = Instant::now();
        while self.told() != told {
            assert!(begin.elapsed() < PATIENCE, "{:?} instead of {told:?}", self.told());
            self.step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn a_game_that_goes_back_hears_the_same_again() {
    let (address, server, heard) = server();
    let mut game = Game::new(&address);
    server.send("one").unwrap();
    game.until("one ");
    let one = game.host.tick();
    server.send("two").unwrap();
    game.until("one two ");
    let two = game.host.tick();
    (0..70).for_each(|_| game.step());
    server.send("ask").unwrap();
    game.until("one two ask ");
    assert_eq!(heard.recv_timeout(PATIENCE).unwrap(), "answer to one two ask ");
    let last = game.host.tick();
    for (tick, told) in [(one, "one "), (two, "one two "), (last, "one two ask "), (two - 1, "one ")] {
        game.host.rewind_to_tick(&mut game.world, tick).unwrap();
        assert_eq!((game.host.tick(), &*game.told()), (tick, told));
    }
    // Back where it was, it goes on as if nothing had been, and has sent nothing twice.
    game.host.rewind_to_tick(&mut game.world, last).unwrap();
    server.send("ask").unwrap();
    game.until("one two ask ask ");
    assert_eq!(heard.recv_timeout(PATIENCE).unwrap(), "answer to one two ask ask ");
    assert!(heard.try_recv().is_err());
}

#[test]
fn a_game_that_goes_on_from_before_its_answer_loses_the_connection() {
    let (address, server, heard) = server();
    let mut game = Game::new(&address);
    server.send("one").unwrap();
    game.until("one ");
    let one = game.host.tick();
    server.send("ask").unwrap();
    game.until("one ask ");
    assert_eq!(heard.recv_timeout(PATIENCE).unwrap(), "answer to one ask ");
    game.host.rewind_to_tick(&mut game.world, one).unwrap();
    game.until("one WebSocketState.lost");
    assert_eq!(heard.recv_timeout(PATIENCE).unwrap(), "goodbye 1001");
}

#[test]
fn a_game_that_has_not_asked_for_the_network_has_none() {
    let refused = host(&PROJECT.replace("uses: [net]", ""), SCRIPT, "127.0.0.1:1").err().unwrap();
    assert!(refused.contains("Write `uses: [net]` in project.hor"), "{refused}");
}

#[test]
fn a_game_hears_that_nobody_is_there() {
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    Game::new(&nobody).until("nobody is there");
}

/// The line of `script` with `text`.
fn line_of(script: &str, text: &str) -> usize {
    script.lines().position(|line| line.contains(text)).unwrap() + 1
}

#[test]
fn a_mistake_behind_a_message_is_one_of_its_script() {
    const WRONG: &str = "this.told += $\"{1 / (message.text.length - 3)} \";";
    let script = SCRIPT.replace("this.told += message.text + \" \";", WRONG);
    let (address, server, _heard) = server();
    let mut game = Game::of(&script, &address, 0);
    server.send("three").unwrap();
    game.until("0 ");
    server.send("one").unwrap();
    let begin = Instant::now();
    let fault = loop {
        assert!(begin.elapsed() < PATIENCE);
        if let Err(fault) = game.host.step(&mut game.world, DT, &TickInput::default()) {
            break fault;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!((fault.entity, &*fault.type_name, fault.line), (Some(game.probe), "Probe", line_of(&script, WRONG)), "{fault}");
}

#[test]
fn a_debugger_stops_in_a_script_that_a_message_woke() {
    let (address, server, _heard) = server();
    let mut game = Game::new(&address);
    server.send("one").unwrap();
    game.until("one ");
    let mut seq = 0;
    let mut ask = |host: &mut GameplayHost, command: &str, arguments: Json| {
        seq += 1;
        host.debug_message(Some("/games/one"), &json!({"type":"request","seq":seq,"command":command,"arguments":arguments}));
        let said = host.take_debug_messages();
        let answer = said.iter().find(|said| said["request_seq"] == seq).unwrap_or_else(|| panic!("{command}: {said:?}"));
        assert_eq!(answer["success"], true, "{answer}");
    };
    let at = line_of(SCRIPT, "this.told += message.text");
    ask(&mut game.host, "initialize", json!({}));
    ask(&mut game.host, "attach", json!({}));
    ask(&mut game.host, "setBreakpoints", json!({"source":{"path":"/games/one/scripts/Probe.hor"},"breakpoints":[{"line":at}]}));
    ask(&mut game.host, "configurationDone", json!({}));
    // Both are there in the same tick, most of the time.
    server.send("two").unwrap();
    server.send("three").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let (begin, mut stops) = (Instant::now(), 0);
    while game.told() != "one two three " {
        assert!(begin.elapsed() < PATIENCE, "{:?} after {stops} stops", game.told());
        if game.host.is_stopped() {
            stops += 1;
            ask(&mut game.host, "continue", json!({"threadId":1}));
        }
        game.host.step(&mut game.world, DT, &TickInput::default()).unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(stops, 2);
}

/// How much of a tick a thousand small messages a second take in a game, each read as JSON into a struct. It should lose less than
/// 0.1 ms, without a history as in a published game and with one as in the editor.
#[test]
#[ignore = "a measurement"]
fn what_a_thousand_messages_a_second_cost_a_game() {
    const SCRIPT: &str = r#"namespace Test;

struct Step { who: text, x: float, y: float }

behaviour Probe {
    var told: text = "";
    var steps: int = 0;
    var way: float = 0.0;

    on ready {
        let socket = await ws.connect("ws://SERVER/meadow");
        socket.send("ready");
        while true {
            let message = await socket.receive();
            if message == null { break; }
            let step: Step? = try message.json() else null;
            if step == null {
                this.told = $"{this.steps}";
                continue;
            }
            this.steps += 1;
            this.way += step.x;
        }
    }
}
"#;
    const TICKS: usize = 300;
    for history in [0, 600] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            assert_eq!(socket.read().unwrap(), Message::text("ready"));
            // Nothing comes at first, so that it is known what the same tick costs without a message.
            std::thread::sleep(DT_TIME * TICKS as u32);
            let (begun, count) = (Instant::now(), (DT_TIME * TICKS as u32).as_millis() as u64);
            for sent in 0..count {
                std::thread::sleep(Duration::from_millis(sent).saturating_sub(begun.elapsed()));
                socket.send(Message::text(format!("{{\"who\":\"Ann\",\"x\":{sent}.5,\"y\":2.0}}"))).unwrap();
            }
            socket.send(Message::text("done")).unwrap();
            let _ = socket.read();
            count
        });
        let mut game = Game::of(SCRIPT, &address, history);
        let mut costs = vec![];
        let begun = Instant::now();
        while game.told().is_empty() {
            assert!(begun.elapsed() < PATIENCE);
            std::thread::sleep((DT_TIME * costs.len() as u32).saturating_sub(begun.elapsed()));
            let started = Instant::now();
            game.host.step(&mut game.world, DT, &TickInput::default()).unwrap();
            costs.push(started.elapsed());
            game.world.update(DT);
        }
        let told = game.told();
        let middle = |mut costs: Vec<Duration>| {
            costs.sort();
            (costs[costs.len() / 2], costs[costs.len() * 95 / 100])
        };
        // The first second of each half is left out, as the machine code comes in it.
        let (without, with) = (middle(costs[64..TICKS - 8].to_vec()), middle(costs[TICKS + 64..TICKS * 2 - 8].to_vec()));
        println!("history of {history} ticks, {told} messages. Without any (middle, 95 of 100): {without:?}. With about 16 in a tick: {with:?}");
        drop(game);
        assert_eq!(server.join().unwrap().to_string(), told);
    }
}
