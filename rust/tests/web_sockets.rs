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
use tungstenite::Message;

const DT: f32 = 1.0 / 64.0;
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

fn host(manifest: &str, address: &str) -> Result<(GameplayHost, SceneAssets), String> {
    let files = [
        ("project.hor", manifest.to_owned()),
        ("scripts/Probe.hor", SCRIPT.replace("SERVER", address)),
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
        let (mut host, scope) = host(PROJECT, address).unwrap_or_else(|error| panic!("{error}"));
        host.record_history(600);
        let mut world = World::new();
        world.resources.insert(scope.clone());
        let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
        let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
        assert!(report.is_clean(), "{report:?}");
        world.initialize_all();
        let probe = world.find("Probe").unwrap();
        Self { host, world, probe }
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
    game.until("one lost");
    assert_eq!(heard.recv_timeout(PATIENCE).unwrap(), "goodbye 1001");
}

#[test]
fn a_game_that_has_not_asked_for_the_network_has_none() {
    let refused = host(&PROJECT.replace("uses: [net]", ""), "127.0.0.1:1").err().unwrap();
    assert!(refused.contains("Write `uses: [net]` in project.hor"), "{refused}");
}

#[test]
fn a_game_hears_that_nobody_is_there() {
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    Game::new(&nobody).until("nobody is there");
}
