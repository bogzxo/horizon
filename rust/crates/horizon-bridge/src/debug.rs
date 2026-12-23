//! A debugger's messages on the link of a running game.
//!
//! Both sides send the plain messages of the Debug Adapter Protocol, one in each
//! bridge message. The game also sends some that nobody asked for, as when a
//! script stops at a breakpoint. For the tool that has a debugger's client for
//! streams already, [`over`] makes streams of the link.
//!
//! One debugger can leave a game and the next one come while the last words of
//! the first are still on their way. So each has a number, which is in the field
//! `session` of its messages and of the game's messages to it.
use crate::protocol::BridgeMessage;
use crate::session::MemoryLink;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

pub const MESSAGE_TYPE: &str = "debug_adapter";
/// The longest message a client may send.
const MOST_BYTES: usize = 1 << 20;

/// Wraps a message of the debugger for the link.
pub fn message(packet: Value) -> BridgeMessage {
    BridgeMessage::Other(json!({ "type": MESSAGE_TYPE, "message": packet }))
}

/// The debugger's message in `message`, if it has one.
pub fn packet(message: &BridgeMessage) -> Option<&Value> {
    match message {
        BridgeMessage::Other(value) if value["type"] == MESSAGE_TYPE => value.get("message"),
        _ => None,
    }
}

/// Streams for a debugger's client. What the client writes goes to the game over
/// `link`, and whoever reads the link gives [`Inbox::push`] what the game sent.
pub fn over(link: MemoryLink) -> (Inbox, Input, Output) {
    static SESSIONS: AtomicU64 = AtomicU64::new(1);
    let session = SESSIONS.fetch_add(1, Ordering::Relaxed);
    let (sender, receiver) = channel();
    let input = Input {
        receiver,
        rest: Vec::new(),
        at: 0,
    };
    let output = Output {
        link,
        session,
        bytes: Vec::new(),
    };
    (Inbox { sender, session }, input, output)
}

/// Takes the game's messages to the client. The client's stream ends when it is
/// dropped, as it should be when the game ends.
#[derive(Debug)]
pub struct Inbox {
    sender: Sender<Vec<u8>>,
    session: u64,
}
impl Inbox {
    /// False when the client is gone. What the game tells another debugger is
    /// left out.
    pub fn push(&self, packet: &Value) -> bool {
        if packet["session"]
            .as_u64()
            .is_some_and(|to| to != self.session)
        {
            return true;
        }
        let body = packet.to_string();
        let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        self.sender.send(framed.into_bytes()).is_ok()
    }
}

/// What the client reads. It blocks until there is something.
#[derive(Debug)]
pub struct Input {
    receiver: Receiver<Vec<u8>>,
    rest: Vec<u8>,
    at: usize,
}
impl Read for Input {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if to.is_empty() {
            return Ok(0);
        }
        while self.at == self.rest.len() {
            match self.receiver.recv() {
                Ok(next) => (self.rest, self.at) = (next, 0),
                Err(_) => return Ok(0),
            }
        }
        let count = to.len().min(self.rest.len() - self.at);
        to[..count].copy_from_slice(&self.rest[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

/// What the client writes to.
#[derive(Debug)]
pub struct Output {
    link: MemoryLink,
    session: u64,
    bytes: Vec<u8>,
}
impl Output {
    /// Takes the first whole message out of what was written.
    fn next(&mut self) -> io::Result<Option<Value>> {
        let invalid = |why| io::Error::new(io::ErrorKind::InvalidData, why);
        let end = self.bytes.windows(4).position(|w| w == b"\r\n\r\n");
        let Some(end) = end else {
            return match self.bytes.len() > 8192 {
                true => Err(invalid("the headers of a debugger's message do not end")),
                false => Ok(None),
            };
        };
        let headers = String::from_utf8_lossy(&self.bytes[..end]);
        let mut lines = headers.lines().filter_map(|line| line.split_once(':'));
        let length = lines.find(|(name, _)| name.eq_ignore_ascii_case("content-length"));
        let length = length.and_then(|(_, value)| value.trim().parse::<usize>().ok());
        let length = length
            .filter(|&n| n <= MOST_BYTES)
            .ok_or_else(|| invalid("a debugger's message has no usable length"))?;
        let body = end + 4;
        if self.bytes.len() < body + length {
            return Ok(None);
        }
        let packet = serde_json::from_slice(&self.bytes[body..body + length])?;
        self.bytes.drain(..body + length);
        Ok(Some(packet))
    }
}
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        while let Some(mut packet) = self.next()? {
            if let Some(fields) = packet.as_object_mut() {
                fields.insert("session".into(), self.session.into());
            }
            self.link
                .send(&message(packet))
                .map_err(|e| io::Error::new(io::ErrorKind::BrokenPipe, e.to_string()))?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_of_streams_talks_over_the_link() {
        let (editor, mut game) = MemoryLink::pair();
        let (inbox, mut input, mut output) = over(editor);
        let first = json!({"seq":1,"type":"request","command":"initialize"});
        let second = json!({"seq":2,"type":"request","command":"attach","arguments":{"cwd":"/ä"}});
        let mut bytes = Vec::new();
        for packet in [&first, &second] {
            let body = packet.to_string();
            bytes.extend(format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes());
        }
        // However the client cuts them.
        for part in bytes.chunks(7) {
            output.write_all(part).unwrap();
        }
        for sent in [first, second] {
            let got = game.try_read_message().unwrap().unwrap();
            let mut got = packet(&got).unwrap().clone();
            assert!(got.as_object_mut().unwrap().remove("session").is_some());
            assert_eq!(got, sent);
        }
        assert!(game.try_read_message().unwrap().is_none());

        let stopped = json!({"seq":1,"type":"event","event":"stopped"});
        assert!(inbox.push(&stopped));
        drop(inbox);
        let mut text = String::new();
        input.read_to_string(&mut text).unwrap();
        let body = text.split_once("\r\n\r\n").unwrap().1;
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), stopped);
        assert!(packet(&BridgeMessage::Ping { id: None }).is_none());
    }

    #[test]
    fn a_debugger_hears_nothing_that_is_for_the_one_before() {
        let (editor, mut game) = MemoryLink::pair();
        let mut clients = [over(editor.clone()), over(editor)];
        let mut numbers = Vec::new();
        for (_, _, output) in &mut clients {
            output.write_all(b"Content-Length: 2\r\n\r\n{}").unwrap();
            let sent = game.try_read_message().unwrap().unwrap();
            numbers.push(packet(&sent).unwrap()["session"].clone());
        }
        assert_ne!(numbers[0], numbers[1]);
        let [_, (inbox, mut input, _)] = clients;
        for (seq, to) in [&numbers[0], &numbers[1], &Value::Null]
            .into_iter()
            .enumerate()
        {
            assert!(inbox.push(&json!({"seq":seq,"event":"terminated","session":to})));
        }
        drop(inbox);
        let mut text = String::new();
        input.read_to_string(&mut text).unwrap();
        let heard = [0, 1, 2].map(|seq| text.contains(&format!("\"seq\":{seq}")));
        assert_eq!(heard, [false, true, true]);
    }

    #[test]
    fn a_game_that_ended_and_nonsense_are_errors() {
        let (editor, game) = MemoryLink::pair();
        let (_inbox, _input, mut output) = over(editor.clone());
        assert!(output.write_all(b"Content-Length: many\r\n\r\n").is_err());
        let (_inbox, _input, mut output) = over(editor);
        game.close();
        assert!(output.write_all(b"Content-Length: 2\r\n\r\n{}").is_err());
    }
}
