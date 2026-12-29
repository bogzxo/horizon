//! Where an editor waits for the game that it starts, and who isn't let in there.

#![cfg(all(feature = "editor", not(target_arch = "wasm32")))]

use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use horizon_bridge::editor::{Caller, GameDoor};
use horizon_bridge::json::{Value, json};
use horizon_bridge::{BridgeConnection, BridgeMessage, WORD_VARIABLE, connect_endpoint};

const LIMIT: Duration = Duration::from_secs(10);

/// The word that a program finds in its environment which the editor starts.
fn word_of(door: &GameDoor) -> String {
    let mut program = Command::new("game");
    door.let_in(&mut program);
    let found = program.get_envs().find(|(name, _)| *name == WORD_VARIABLE).and_then(|(_, word)| word);
    found.expect("it is told").to_str().expect("plain text").to_owned()
}

fn hello(word: Option<&str>) -> Value {
    let mut hello = json!({ "type": "hello", "protocolVersion": 1, "processName": "game" });
    if let Some(word) = word {
        hello["word"] = word.into();
    }
    hello
}

fn until<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + LIMIT;
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Whether the other end closes a connection without having said anything.
fn is_sent_away(mut caller: BridgeConnection) -> bool {
    matches!(caller.read_message(), Ok(None) | Err(_))
}

fn called(door: &mut GameDoor, word: &str) -> (BridgeConnection, Caller) {
    let mut game = connect_endpoint(door.endpoint()).expect("the door is there");
    game.send_json(&hello(Some(word))).expect("hello");
    let caller = until("the game comes in", || door.game());
    (game, caller)
}

#[test]
fn the_game_comes_in_with_its_word_and_both_talk_at_once() {
    let mut door = GameDoor::open().expect("a door");
    let (endpoint, word) = (door.endpoint().to_owned(), word_of(&door));
    assert!(!endpoint.contains(&word) && !format!("{door:?}").contains(&word), "the word is for the game only");
    assert!(door.game().is_none(), "nobody has called");
    let (game, mut editor) = called(&mut door, &word);
    assert_eq!(editor.hello.process_name, "game");

    // More than a pipe holds, from both sides, while neither reads yet.
    let long = "x".repeat(3 * 1024 * 1024);
    let (mut reader, mut writer) = game.into_halves().expect("two halves");
    let text = long.clone();
    let writes = thread::spawn(move || {
        for number in 0..4 {
            horizon_bridge::write_frame(&mut writer, &json!({ "type": "from the game", "number": number, "text": text })).expect("it is taken");
        }
        writer
    });
    for number in 0..4 {
        let message = json!({ "type": "from the editor", "number": number, "text": long });
        editor.link.send(&BridgeMessage::Other(message)).expect("it is taken");
    }
    for number in 0..4 {
        let message = horizon_bridge::read_frame(&mut reader).expect("a message").expect("a message");
        assert_eq!((&message["type"], &message["number"]), (&json!("from the editor"), &json!(number)));
        let message = until("an answer", || editor.link.try_read_message().expect("a message")).to_json();
        assert_eq!((&message["type"], &message["number"]), (&json!("from the game"), &json!(number)));
        assert_eq!(message["text"].as_str().map(str::len), Some(long.len()));
    }
    let _writer = writes.join().expect("all was written");

    // The game hears when the editor leaves.
    drop(editor);
    assert!(matches!(horizon_bridge::read_frame(&mut reader), Ok(None) | Err(_)));
}

#[test]
fn whoever_doesnt_know_the_word_is_sent_away_and_the_game_still_comes_in() {
    let mut door = GameDoor::open().expect("a door");
    let (endpoint, word) = (door.endpoint().to_owned(), word_of(&door));
    let caller = |message: Value| {
        let mut caller = connect_endpoint(&endpoint).expect("the door is there");
        caller.send_json(&message).expect("it is taken");
        caller
    };
    let others = [caller(hello(None)), caller(hello(Some("guessed"))), caller(hello(Some(""))), caller(json!({ "type": "ping", "id": 1 }))];
    let silent = connect_endpoint(&endpoint).expect("the door is there");
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_millis(300) {
        assert!(door.game().is_none());
        thread::sleep(Duration::from_millis(5));
    }
    assert!(others.into_iter().all(is_sent_away));

    // While one that says nothing still waits.
    let (_game, mut editor) = called(&mut door, &word);
    assert!(editor.link.try_read_message().expect("open").is_none());
    assert!(is_sent_away(silent));
}

#[test]
fn a_crowd_at_the_door_doesnt_keep_the_game_out() {
    let mut door = GameDoor::open().expect("a door");
    let (endpoint, word) = (door.endpoint().to_owned(), word_of(&door));
    let mut crowd = Vec::new();
    for _ in 0..40 {
        // With all ends taken the system refuses a call at once.
        crowd.extend(connect_endpoint(&endpoint).ok());
        assert!(door.game().is_none());
    }
    let mut game = until("a place at the door", || {
        assert!(door.game().is_none());
        connect_endpoint(&endpoint).ok()
    });
    game.send_json(&hello(Some(&word))).expect("hello");
    until("the game comes in", || door.game());
}

#[test]
fn a_game_that_starts_anew_comes_in_again_and_nobody_after_the_door_is_gone() {
    let mut door = GameDoor::open().expect("a door");
    let (endpoint, word) = (door.endpoint().to_owned(), word_of(&door));
    let (first, mut editor) = called(&mut door, &word);
    drop(first);
    until("the end of the first", || editor.link.is_closed().then_some(()));
    let _ = editor.link.try_read_message();
    let (mut second, mut editor) = called(&mut door, &word);

    // A connection outlives its door.
    drop(door);
    until("the end of the door", || connect_endpoint(&endpoint).is_err().then_some(()));
    second.send_json(&json!({ "type": "ping", "id": 7 })).expect("it is taken");
    let message = until("a message", || editor.link.try_read_message().expect("open"));
    assert_eq!(message, BridgeMessage::Ping { id: Some(7) });

    // Each door has a word and a name of its own.
    let (one, other) = (GameDoor::open().expect("a door"), GameDoor::open().expect("a door"));
    assert!(one.endpoint() != other.endpoint() && word_of(&one) != word_of(&other));
}
