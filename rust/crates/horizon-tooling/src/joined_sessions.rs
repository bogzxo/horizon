//! One debug session made of those of an adapter that opens a new one for each process.
//!
//! vscode-js-debug is a server. The first connection starts the program, and for the program itself and for every process that it
//! starts the adapter asks for another connection (`startDebugging`). An editor that shows one program wants one session, so this
//! stands between the two: the client sees one adapter whose threads are all of them.
//!
//! Numbers of threads, frames, values and sources go through [`Joined`] with the number of their connection in them, so it knows
//! whom a question belongs to. Breakpoints have numbers of their own, because one of the client is one in each process.
//!
//! The client can add a program too, with the request that the adapter uses, `startDebugging`. That is how the page of a server
//! gets into the session of the server: the browser is one more program in it. Programs of other adapters are part of the session
//! from its start as [`Beside`], and what they write has their name in front of each line. It ends with the first program.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead as _, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::debug_session::{DebugSession, Streams, hand_on};
use crate::framing::{ContentLengthReader, ContentLengthWriter};

/// Stands in an argument of an adapter that is a server: it chooses a port itself and writes it at the end of its first line.
pub const SERVES: &str = "{serves}";

/// How long an adapter may take to say where it listens.
const LISTENS_WITHIN: Duration = Duration::from_secs(20);
/// How many connections there can be at once, with the first one. The numbers of DAP have 31 bits, so this leaves 8 million of
/// each kind to one connection.
const MOST: usize = 256;
/// The connection that started the program.
const FIRST: usize = 0;
/// How long the adapters of other programs may take to end them.
const LEAVES_WITHIN: Duration = Duration::from_secs(2);

/// A program that is debugged beside the first one, by an adapter of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Beside {
    /// Stands in front of the names of its threads.
    pub name: String,
    pub command: String,
    /// As for [`DebugSession::start`].
    pub arguments: Vec<String>,
    pub folder: Option<PathBuf>,
    /// The type of its launch, such as [`PYTHON`](crate::dap_session::PYTHON).
    pub kind: String,
    /// See [`LaunchOptions::into_launch`](crate::dap_session::LaunchOptions::into_launch).
    pub launch: Value,
}

/// Where a connection leads.
#[derive(Debug, Clone, PartialEq)]
enum To {
    /// The server that this connection is to.
    ServerOf(usize),
    Adapter(Box<Beside>),
}

/// A message on its way.
#[derive(Debug, Clone, PartialEq)]
enum Out {
    Client(Value),
    Adapter(usize, Value),
    /// A connection is needed that has this number from now on.
    Open(usize, To),
    /// Nothing comes over this one any more.
    Close(usize),
}

/// What an answer of the adapter is for.
#[derive(Debug, Clone)]
enum For {
    /// Nobody. What the client asked for is answered by another one.
    Nobody,
    /// A question of the client, by its number.
    Client(i64),
    /// A question that all of them were asked, by the number of its round.
    Round(u64),
    /// The breakpoints of a file, whose numbers are those of the client. With the round, if the client waits.
    Stops(Vec<i64>, Option<u64>),
    /// The first message of a new connection.
    Hello,
    /// The start of another program. The client only hears of it when it fails.
    Start,
}

/// A question of the client that several connections answer.
#[derive(Debug)]
struct Round {
    asked: i64,
    command: String,
    left: usize,
    body: Value,
}

#[derive(Debug, Default)]
struct Link {
    seq: i64,
    waits: HashMap<i64, For>,
    /// What a new connection launches or attaches to when it has been greeted.
    start: Option<(String, Value)>,
    /// It has its breakpoints and runs.
    is_set: bool,
    /// The adapter opens a session for each process, and says itself when a thread goes on.
    is_server: bool,
    /// The program, where there are several.
    name: String,
    /// The start of a line it writes whose end hasn't come yet.
    begun: String,
    threads: Vec<i64>,
    /// The number that a breakpoint has for the client, by the one it has here.
    stops: HashMap<i64, i64>,
}

impl Link {
    /// The lines that are whole with `text`, each with the name of the program in front.
    fn whole_lines(&mut self, text: &str) -> Option<String> {
        self.begun.push_str(text);
        let end = self.begun.rfind('\n')? + 1;
        let rest = self.begun.split_off(end);
        let whole = std::mem::replace(&mut self.begun, rest);
        Some(whole.split_inclusive('\n').map(|line| format!("{} | {line}", self.name)).collect())
    }
}

/// Puts the sessions together. It does no input or output itself.
#[derive(Debug, Default)]
struct Joined {
    links: BTreeMap<usize, Link>,
    seq: i64,
    hello: Value,
    /// What was set by the client, for each connection that comes later: the last of every kind, and for each file.
    settings: BTreeMap<String, Value>,
    files: BTreeMap<String, (Value, Vec<i64>)>,
    /// The breakpoints that are in the program, by the client's numbers.
    in_place: HashMap<i64, bool>,
    last_stop: i64,
    rounds: HashMap<u64, Round>,
    last_round: u64,
    /// The threads that stand still with the message that said so, the latest at the end.
    standing: Vec<(i64, Value)>,
    is_begun: bool,
    /// The client knows how the program ended.
    has_exited: bool,
    /// The programs that start with the first one.
    others: Vec<Beside>,
}

fn outer(inner: i64, link: usize) -> i64 {
    inner * MOST as i64 + link as i64
}

/// The fields whose numbers belong to one connection. A reference of 0 says that there is nothing.
fn is_number_of_a_link(name: &str) -> bool {
    matches!(name, "threadId" | "frameId" | "variablesReference" | "sourceReference" | "targetId")
}

/// Writes the number of the connection into everything that has numbers of its own.
fn to_client(value: &mut Value, link: usize) {
    match value {
        Value::Array(all) => all.iter_mut().for_each(|value| to_client(value, link)),
        Value::Object(fields) => {
            for (name, value) in fields {
                match value.as_i64() {
                    Some(0) if name.ends_with("Reference") => {}
                    Some(number) if is_number_of_a_link(name) => *value = outer(number, link).into(),
                    _ => to_client(value, link),
                }
            }
        }
        _ => {}
    }
}

/// Takes it out again and says whose it was.
fn to_adapter(arguments: &mut Value) -> Option<usize> {
    let mut link = None;
    for (name, value) in arguments.as_object_mut()? {
        match value.as_i64() {
            Some(number) if is_number_of_a_link(name) && number > 0 => {
                link = Some(number as usize % MOST);
                *value = (number / MOST as i64).into();
            }
            _ if name == "source" => link = to_adapter(value).or(link),
            _ => {}
        }
    }
    link
}

/// The things in the answer to `command` that are called by an `id` of their connection.
fn listed(command: &str) -> Option<&'static str> {
    match command {
        "threads" => Some("threads"),
        "stackTrace" => Some("stackFrames"),
        "stepInTargets" | "gotoTargets" => Some("targets"),
        _ => None,
    }
}

impl Joined {
    /// `is_server` says whether the first adapter opens a session for each process.
    fn new(is_server: bool, others: Vec<Beside>) -> Self {
        let mut joined = Self { others, ..Self::default() };
        joined.links.insert(FIRST, Link { is_server, ..Link::default() });
        joined
    }

    /// The connections of processes, or nothing before there is one. The first one of a server has none itself.
    fn processes(&self) -> Vec<usize> {
        self.links.iter().filter(|(number, link)| link.is_set && !(**number == FIRST && link.is_server)).map(|(number, _)| *number).collect()
    }

    /// Those without the first one, which is asked for the client.
    fn other_processes(&self) -> Vec<usize> {
        self.processes().into_iter().filter(|link| *link != FIRST).collect()
    }

    fn ask(&mut self, link: usize, command: &str, arguments: Value, purpose: For, out: &mut Vec<Out>) {
        let Some(to) = self.links.get_mut(&link) else { return };
        to.seq += 1;
        to.waits.insert(to.seq, purpose);
        out.push(Out::Adapter(link, json!({ "seq": to.seq, "type": "request", "command": command, "arguments": arguments })));
    }

    fn tell(&mut self, mut message: Value, out: &mut Vec<Out>) {
        self.seq += 1;
        message["seq"] = self.seq.into();
        out.push(Out::Client(message));
    }

    fn event(&mut self, name: &str, body: Value, out: &mut Vec<Out>) {
        self.tell(json!({ "type": "event", "event": name, "body": body }), out);
    }

    fn answer(&mut self, asked: i64, command: &str, body: Value, out: &mut Vec<Out>) {
        self.tell(json!({ "type": "response", "request_seq": asked, "success": true, "command": command, "body": body }), out);
    }

    fn round(&mut self, asked: i64, command: &str, left: usize, body: Value) -> u64 {
        self.last_round += 1;
        self.rounds.insert(self.last_round, Round { asked, command: command.to_owned(), left, body });
        self.last_round
    }

    /// One more of a round has answered. The last one answers the client.
    fn round_goes_on(&mut self, number: u64, add: impl FnOnce(&mut Value), out: &mut Vec<Out>) {
        let Some(round) = self.rounds.get_mut(&number) else { return };
        add(&mut round.body);
        round.left -= 1;
        if round.left == 0
            && let Some(mut round) = self.rounds.remove(&number)
        {
            if round.command == "setBreakpoints" {
                for stop in round.body["breakpoints"].as_array_mut().into_iter().flatten() {
                    let is_there = stop["id"].as_i64().is_some_and(|id| self.in_place.get(&id) == Some(&true));
                    stop["verified"] = is_there.into();
                }
            }
            self.answer(round.asked, &round.command, round.body, out);
        }
    }

    /// The number of a connection that isn't there yet.
    fn free(&self) -> Option<usize> {
        (FIRST + 1..MOST).find(|number| !self.links.contains_key(number))
    }

    /// Opens a connection to the server of `by` and starts there what `asked` says, the arguments of `startDebugging`.
    fn open(&mut self, number: usize, by: usize, mut asked: Value, out: &mut Vec<Out>) {
        let start = (asked["request"].as_str().unwrap_or("launch").to_owned(), asked["configuration"].take());
        let name = self.links.get(&by).map(|link| link.name.clone()).unwrap_or_default();
        self.links.insert(number, Link { start: Some(start), is_server: true, name, ..Link::default() });
        out.push(Out::Open(number, To::ServerOf(by)));
        self.ask(number, "initialize", self.hello.clone(), For::Hello, out);
    }

    /// Starts the other programs.
    fn start_others(&mut self, out: &mut Vec<Out>) {
        for mut other in std::mem::take(&mut self.others) {
            let Some(number) = self.free() else { return };
            let is_server = other.arguments.iter().any(|argument| argument.contains(SERVES));
            let start = Some((other.launch["request"].as_str().unwrap_or("launch").to_owned(), other.launch.take()));
            self.links.insert(number, Link { start, is_server, name: other.name.clone(), ..Link::default() });
            let mut hello = self.hello.clone();
            hello["adapterID"] = other.kind.clone().into();
            out.push(Out::Open(number, To::Adapter(Box::new(other))));
            self.ask(number, "initialize", hello, For::Hello, out);
        }
    }

    fn says(&mut self, text: String, out: &mut Vec<Out>) {
        self.event("output", json!({ "category": "stderr", "output": text }), out);
    }

    /// What each program but the first is told when the session ends.
    fn leave(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        for link in self.links.keys().copied().filter(|link| *link != FIRST).collect::<Vec<_>>() {
            self.ask(link, "disconnect", json!({ "terminateDebuggee": true }), For::Nobody, &mut out);
        }
        out
    }

    // ---- from the client ------------------------------------------------------------------

    fn from_client(&mut self, mut message: Value) -> Vec<Out> {
        let mut out = Vec::new();
        // The adapter asks the client nothing that gets through, so there are only requests.
        if message["type"] != "request" {
            return out;
        }
        let asked = message["seq"].as_i64().unwrap_or(0);
        let command = message["command"].as_str().unwrap_or_default().to_owned();
        let mut arguments = message["arguments"].take();
        match command.as_str() {
            "initialize" => {
                arguments["supportsStartDebuggingRequest"] = true.into();
                self.hello = arguments.clone();
                self.ask(FIRST, &command, arguments, For::Client(asked), &mut out);
            }
            "launch" | "attach" | "configurationDone" => {
                self.ask(FIRST, &command, arguments, For::Client(asked), &mut out);
                if command == "launch" {
                    self.start_others(&mut out);
                }
            }
            "startDebugging" => {
                let server = self.links.iter().find(|(_, link)| link.is_server).map(|(number, _)| *number);
                match self.free().zip(server) {
                    Some((free, server)) => self.open(free, server, arguments, &mut out),
                    None => self.says("This debugger can't start another program\n".to_owned(), &mut out),
                }
                self.answer(asked, &command, json!({}), &mut out);
            }
            "setBreakpoints" => self.set_stops(asked, arguments, &mut out),
            "setExceptionBreakpoints" | "setFunctionBreakpoints" => {
                self.settings.insert(command.clone(), arguments.clone());
                self.ask(FIRST, &command, arguments.clone(), For::Client(asked), &mut out);
                for link in self.other_processes() {
                    self.ask(link, &command, arguments.clone(), For::Nobody, &mut out);
                }
            }
            "disconnect" | "terminate" => {
                for link in self.other_processes() {
                    self.ask(link, &command, arguments.clone(), For::Nobody, &mut out);
                }
                self.ask(FIRST, &command, arguments, For::Client(asked), &mut out);
            }
            "threads" => {
                let all = self.processes();
                if all.is_empty() {
                    self.answer(asked, &command, json!({ "threads": [] }), &mut out);
                } else {
                    let round = self.round(asked, &command, all.len(), json!({ "threads": [] }));
                    for link in all {
                        self.ask(link, &command, json!({}), For::Round(round), &mut out);
                    }
                }
            }
            _ => {
                let named = to_adapter(&mut arguments).filter(|link| self.links.get(link).is_some_and(|one| *link != FIRST || !one.is_server));
                // One that stands is meant sooner than one that runs.
                let standing = self.standing.last().map(|(thread, _)| *thread as usize % MOST);
                let link = named.or(standing).or_else(|| self.processes().last().copied()).unwrap_or(FIRST);
                if named.is_none()
                    && arguments["threadId"].is_i64()
                    && let Some(thread) = self.links.get(&link).and_then(|link| link.threads.first())
                {
                    // Whoever wants to pause a program knows no thread of it yet.
                    arguments["threadId"] = (*thread).into();
                }
                self.ask(link, &command, arguments, For::Client(asked), &mut out);
            }
        }
        out
    }

    fn set_stops(&mut self, asked: i64, arguments: Value, out: &mut Vec<Out>) {
        let file = arguments["source"]["path"].as_str().unwrap_or_default().to_lowercase();
        let wanted = arguments["breakpoints"].as_array().map(Vec::as_slice).unwrap_or_default();
        let ids: Vec<i64> = wanted.iter().zip(self.last_stop + 1..).map(|(_, id)| id).collect();
        self.last_stop += ids.len() as i64;
        let told: Vec<Value> = wanted.iter().zip(&ids).map(|(stop, id)| json!({ "id": id, "verified": false, "line": stop["line"] })).collect();
        if let Some((_, before)) = self.files.insert(file, (arguments.clone(), ids.clone())) {
            self.in_place.retain(|id, _| !before.contains(id));
        }
        let mut to = self.other_processes();
        to.push(FIRST);
        let round = self.round(asked, "setBreakpoints", to.len(), json!({ "breakpoints": told }));
        for link in to {
            self.ask(link, "setBreakpoints", arguments.clone(), For::Stops(ids.clone(), Some(round)), out);
        }
    }

    // ---- from the adapter -----------------------------------------------------------------

    fn from_adapter(&mut self, link: usize, mut message: Value) -> Vec<Out> {
        let mut out = Vec::new();
        match message["type"].as_str() {
            Some("response") => {
                let number = message["request_seq"].as_i64().unwrap_or(0);
                if let Some(purpose) = self.links.get_mut(&link).and_then(|link| link.waits.remove(&number)) {
                    self.answered(link, purpose, message, &mut out);
                }
            }
            Some("request") => {
                let free = self.free().filter(|_| message["command"] == "startDebugging");
                if let Some(to) = self.links.get_mut(&link) {
                    to.seq += 1;
                    let answer = json!({ "seq": to.seq, "type": "response", "request_seq": message["seq"], "command": message["command"], "success": free.is_some() });
                    out.push(Out::Adapter(link, answer));
                }
                if let Some(free) = free {
                    self.open(free, link, message["arguments"].take(), &mut out);
                }
            }
            Some("event") => {
                let name = message["event"].as_str().unwrap_or_default().to_owned();
                self.happened(link, &name, message["body"].take(), &mut out);
            }
            _ => {}
        }
        out
    }

    fn answered(&mut self, link: usize, purpose: For, mut message: Value, out: &mut Vec<Out>) {
        let command = message["command"].as_str().unwrap_or_default().to_owned();
        match purpose {
            For::Nobody => {}
            For::Hello | For::Start if message["success"] == false => {
                let error = &message["body"]["error"];
                let why = [&error["format"], &message["message"]].into_iter().find_map(Value::as_str).unwrap_or("the debugger gave no reason");
                let what = self.links.get(&link).map(|link| link.name.as_str()).filter(|name| !name.is_empty()).unwrap_or("another program");
                self.says(format!("Can't debug {what}: {why}\n"), out);
                self.gone(link, out);
            }
            For::Start => {}
            For::Hello => {
                if let Some((request, configuration)) = self.links.get_mut(&link).and_then(|link| link.start.take()) {
                    self.ask(link, &request, configuration, For::Start, out);
                }
            }
            For::Client(asked) => {
                to_client(&mut message["body"], link);
                self.number(&command, &mut message["body"], link);
                message["request_seq"] = asked.into();
                let goes_on = message["success"] != false && matches!(command.as_str(), "continue" | "next" | "stepIn" | "stepOut");
                self.tell(message, out);
                // Such an adapter need not say with an event what it was asked to do.
                if goes_on && self.links.get(&link).is_some_and(|link| !link.is_server) {
                    self.goes_on(|thread| thread as usize % MOST == link, out);
                }
            }
            For::Round(round) => {
                let mut body = message["body"].take();
                self.number(&command, &mut body, link);
                let add = |all: &mut Value| {
                    if let (Some(all), Some(new)) = (all["threads"].as_array_mut(), body["threads"].as_array_mut()) {
                        all.append(new);
                    }
                };
                self.round_goes_on(round, add, out);
            }
            For::Stops(ids, round) => {
                for (stop, id) in message["body"]["breakpoints"].as_array().into_iter().flatten().zip(&ids) {
                    if let (Some(own), Some(to)) = (stop["id"].as_i64(), self.links.get_mut(&link)) {
                        to.stops.insert(own, *id);
                    }
                    if stop["verified"] == true {
                        self.stop_is_there(*id, stop, out);
                    }
                }
                if let Some(round) = round {
                    self.round_goes_on(round, |_| {}, out);
                }
            }
        }
    }

    fn number(&self, command: &str, body: &mut Value, link: usize) {
        for one in listed(command).and_then(|name| body[name].as_array_mut()).into_iter().flatten() {
            if let Some(id) = one["id"].as_i64() {
                one["id"] = outer(id, link).into();
            }
            let program = self.links.get(&link).map_or("", |link| link.name.as_str());
            if command == "threads" && !program.is_empty() {
                one["name"] = format!("{program}: {}", one["name"].as_str().unwrap_or_default()).into();
            }
        }
    }

    /// A breakpoint is in one of the processes, and that is enough for it to be in the program.
    fn stop_is_there(&mut self, id: i64, stop: &Value, out: &mut Vec<Out>) {
        if self.in_place.insert(id, true) != Some(true) {
            let line = stop["line"].clone();
            self.event("breakpoint", json!({ "reason": "changed", "breakpoint": { "id": id, "verified": true, "line": line } }), out);
        }
    }

    fn happened(&mut self, link: usize, name: &str, mut body: Value, out: &mut Vec<Out>) {
        let thread = body["threadId"].as_i64();
        match name {
            "initialized" if link == FIRST => {
                if let Some(first) = self.links.get_mut(&FIRST) {
                    first.is_set = true;
                }
                if !std::mem::replace(&mut self.is_begun, true) {
                    self.event(name, body, out);
                }
            }
            "initialized" => {
                // js-debug says it a second time when the process is there.
                if self.links.get_mut(&link).is_none_or(|link| std::mem::replace(&mut link.is_set, true)) {
                    return;
                }
                for (arguments, ids) in self.files.values().cloned().collect::<Vec<_>>() {
                    self.ask(link, "setBreakpoints", arguments, For::Stops(ids, None), out);
                }
                for (command, arguments) in self.settings.clone() {
                    self.ask(link, &command, arguments, For::Nobody, out);
                }
                self.ask(link, "configurationDone", json!({}), For::Nobody, out);
            }
            // The program is over when the first one says so. Until then only one of its processes is.
            "terminated" if link != FIRST => self.gone(link, out),
            "exited" if link != FIRST => {
                let name = self.links.get(&link).map(|link| link.name.clone()).unwrap_or_default();
                if !name.is_empty() {
                    self.says(format!("{name} exited with code {}\n", body["exitCode"].as_i64().unwrap_or_default()), out);
                }
            }
            "exited" => {
                self.has_exited = true;
                self.event(name, body, out);
            }
            "breakpoint" => {
                let own = body["breakpoint"]["id"].as_i64();
                let id = own.and_then(|own| self.links.get(&link)?.stops.get(&own).copied());
                if let Some(id) = id.filter(|_| body["breakpoint"]["verified"] == true) {
                    self.stop_is_there(id, &body["breakpoint"], out);
                }
            }
            "stopped" => {
                let stops = self.links.get(&link).map(|link| &link.stops);
                for id in body.get_mut("hitBreakpointIds").and_then(Value::as_array_mut).into_iter().flatten() {
                    if let Some(own) = id.as_i64().and_then(|own| stops?.get(&own)) {
                        *id = (*own).into();
                    }
                }
                to_client(&mut body, link);
                let thread = body["threadId"].as_i64().unwrap_or(0);
                self.standing.retain(|(other, _)| *other != thread);
                self.standing.push((thread, body.clone()));
                self.event(name, body, out);
            }
            "continued" => {
                let all = body["allThreadsContinued"] == true;
                self.goes_on(|other| if all { other as usize % MOST == link } else { Some(other) == thread.map(|thread| outer(thread, link)) }, out);
            }
            "thread" => {
                if let (Some(thread), Some(link)) = (thread, self.links.get_mut(&link)) {
                    link.threads.retain(|other| *other != thread);
                    if body["reason"] == "started" {
                        link.threads.push(thread);
                    }
                }
                to_client(&mut body, link);
                self.event(name, body, out);
            }
            "output" if body["category"] == "telemetry" => {}
            "output" if link == FIRST && exit_code(&body).is_some() => {
                self.has_exited = true;
                self.event("exited", json!({ "exitCode": exit_code(&body) }), out);
            }
            "terminated" => {
                // js-debug only speaks of a code that isn't 0.
                if !std::mem::replace(&mut self.has_exited, true) {
                    self.event("exited", json!({ "exitCode": 0 }), out);
                }
                self.event(name, body, out);
            }
            "output" if self.links.get(&link).is_some_and(|link| !link.name.is_empty()) => {
                let whole = self.links.get_mut(&link).and_then(|link| link.whole_lines(body["output"].as_str().unwrap_or_default()));
                if let Some(whole) = whole {
                    to_client(&mut body, link);
                    body["output"] = whole.into();
                    self.event(name, body, out);
                }
            }
            // Every file of Node and of all packages, which nobody looks at.
            "loadedSource" | "module" => {}
            _ => {
                to_client(&mut body, link);
                self.event(name, body, out);
            }
        }
    }

    /// Some threads go on. If others still stand, the client hears of the latest of them again, or it would wait for a program that
    /// waits for it.
    fn goes_on(&mut self, is_one: impl Fn(i64) -> bool, out: &mut Vec<Out>) {
        let before = self.standing.len();
        self.standing.retain(|(thread, _)| !is_one(*thread));
        if self.standing.len() == before {
            return;
        }
        match self.standing.last() {
            None => self.event("continued", json!({ "allThreadsContinued": true }), out),
            Some((_, body)) => {
                let body = body.clone();
                self.event("stopped", body, out);
            }
        }
    }

    /// A connection has ended.
    fn gone(&mut self, link: usize, out: &mut Vec<Out>) {
        let Some(mut old) = self.links.remove(&link) else { return };
        if !old.begun.is_empty()
            && let Some(rest) = old.whole_lines("\n")
        {
            self.event("output", json!({ "category": "stdout", "output": rest }), out);
        }
        out.push(Out::Close(link));
        self.goes_on(|thread| thread as usize % MOST == link, out);
        for thread in old.threads {
            self.event("thread", json!({ "reason": "exited", "threadId": outer(thread, link) }), out);
        }
        // Nobody else answers what it was asked.
        for (_, purpose) in old.waits {
            match purpose {
                For::Client(asked) => self.tell(json!({ "type": "response", "request_seq": asked, "success": false, "message": "the process exited" }), out),
                For::Round(round) | For::Stops(_, Some(round)) => self.round_goes_on(round, |_| {}, out),
                For::Stops(_, None) | For::Nobody | For::Hello | For::Start => {}
            }
        }
    }
}

/// js-debug says how the program ended as a line of output only.
fn exit_code(body: &Value) -> Option<i64> {
    body["output"].as_str()?.trim().strip_prefix("Process exited with code ")?.parse().ok()
}

// ---------------------------------------------------------------------------------------------

enum Came {
    /// What the client wrote. Nothing when it is gone.
    Client(Option<Value>),
    Adapter(usize, Option<Value>),
}

/// What the client writes to.
struct ToHub {
    hub: Sender<Came>,
    held: Vec<u8>,
}

impl Write for ToHub {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.held.extend_from_slice(bytes);
        while let Some(head) = self.held.windows(4).position(|four| four == b"\r\n\r\n") {
            let mut reader = ContentLengthReader::new(&self.held[..]);
            let Some(length) = reader.read_headers(true)? else { break };
            let end = head + 4 + usize::try_from(length).map_err(io::Error::other)?;
            if self.held.len() < end {
                break;
            }
            let message = serde_json::from_slice(&self.held[head + 4..end])?;
            self.held.drain(..end);
            self.hub.send(Came::Client(Some(message))).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for ToHub {
    fn drop(&mut self) {
        let _ = self.hub.send(Came::Client(None));
    }
}

/// What the client reads from.
struct FromHub {
    messages: Receiver<Vec<u8>>,
    held: io::Cursor<Vec<u8>>,
}

impl Read for FromHub {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        loop {
            let read = self.held.read(to)?;
            if read > 0 || to.is_empty() {
                return Ok(read);
            }
            match self.messages.recv() {
                Ok(next) => self.held = io::Cursor::new(next),
                Err(_) => return Ok(0),
            }
        }
    }
}

/// The port at the end of a line such as `Debug server listening at 127.0.0.1:4711`.
fn port_in(line: &str) -> Option<u16> {
    line.trim().rsplit_once(':')?.1.parse().ok()
}

/// Reads until the server says where it listens. What it writes afterwards is read too, or it would wait for a reader.
fn port_of(pipe: ChildStdout) -> io::Result<u16> {
    let (says, said) = mpsc::channel();
    thread::Builder::new().name("debug-server-stdout".into()).spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if let Some(port) = port_in(&line) {
                let _ = says.send(port);
            }
        }
    })?;
    said.recv_timeout(LISTENS_WITHIN).map_err(|why| {
        io::Error::other(match why {
            RecvTimeoutError::Timeout => "the debugger doesn't accept connections",
            RecvTimeoutError::Disconnected => "the debugger exited before it accepted a connection",
        })
    })
}

/// The way to an adapter.
enum Way {
    /// A server of which the first connection finds out the port from what it writes.
    Server(Arc<OnceLock<u16>>, Option<ChildStdout>),
    Streams(Box<dyn Read + Send>, Box<dyn Write + Send>),
}

/// The two directions of a connection, and what ends it if closing them doesn't.
type Ends = (Box<dyn Read + Send>, Box<dyn Write + Send>, Option<TcpStream>);

impl Way {
    /// Starts an adapter. Its answers and what its program writes come to `hub` with this number.
    fn start(mut process: Command, arguments: &[String], number: usize, hub: &Sender<Came>) -> io::Result<(Option<Child>, Self)> {
        if arguments.iter().any(|argument| argument.contains(SERVES)) {
            // 0 lets the server choose a free port.
            process.args(arguments.iter().map(|argument| argument.replace(SERVES, "0")));
            process.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = process.spawn()?;
            let said = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
            return Ok((Some(child), Self::Server(Arc::default(), Some(said))));
        }
        let Streams { input, output, child, pipes } = Streams::start(process, arguments)?;
        for (category, pipe, ended) in pipes {
            let hub = hub.clone();
            hand_on(category, pipe, ended, move |text| _ = hub.send(Came::Adapter(number, Some(wrote(category, &text)))));
        }
        Ok((child, Self::Streams(input, output)))
    }

    fn connect(self) -> io::Result<Ends> {
        let (port, said) = match self {
            Self::Streams(input, output) => return Ok((input, output, None)),
            Self::Server(port, said) => (port, said),
        };
        if let Some(said) = said {
            let _ = port.set(port_of(said)?);
        }
        let port = *port.get().ok_or_else(|| io::Error::other("the debugger doesn't accept connections"))?;
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        stream.set_nodelay(true)?;
        Ok((Box::new(stream.try_clone()?), Box::new(stream.try_clone()?), Some(stream)))
    }
}

/// An event of an adapter about what its program wrote.
fn wrote(category: &str, text: &str) -> Value {
    json!({ "type": "event", "event": "output", "body": { "category": category, "output": text } })
}

/// The connections to the adapters by their numbers.
struct Hub {
    hub: Sender<Came>,
    /// What goes out over a connection, and the port of its server.
    open: HashMap<usize, (Sender<Value>, Option<Arc<OnceLock<u16>>>)>,
    /// The adapters of the other programs.
    children: Vec<Child>,
}

impl Hub {
    /// Threads of its own connect, read and write, as an adapter may take seconds until it listens. What is sent meanwhile waits.
    fn connect(&mut self, number: usize, way: Way) {
        let (messages, waiting) = mpsc::channel::<Value>();
        let server = if let Way::Server(port, _) = &way { Some(Arc::clone(port)) } else { None };
        self.open.insert(number, (messages, server));
        let hub = self.hub.clone();
        let writes = move || {
            let (input, output, stream) = match way.connect() {
                Ok(ends) => ends,
                Err(why) => {
                    let _ = hub.send(Came::Adapter(number, Some(wrote("stderr", &format!("Can't reach the debugger: {why}\n")))));
                    let _ = hub.send(Came::Adapter(number, None));
                    return;
                }
            };
            let reads = move || {
                let mut reader = ContentLengthReader::new(input);
                while let Ok(Some(body)) = reader.read_message(true) {
                    if let Ok(message) = serde_json::from_slice(&body)
                        && hub.send(Came::Adapter(number, Some(message))).is_err()
                    {
                        return;
                    }
                }
                let _ = hub.send(Came::Adapter(number, None));
            };
            if thread::Builder::new().name(format!("debug-server-{number}")).spawn(reads).is_err() {
                return;
            }
            let mut writer = ContentLengthWriter::new(output);
            for message in waiting {
                // Its reader says so when the connection is gone.
                if writer.write_message(&message).is_err() {
                    break;
                }
            }
            if let Some(stream) = stream {
                let _ = stream.shutdown(Shutdown::Both);
            }
        };
        if thread::Builder::new().name(format!("debug-server-{number}-writes")).spawn(writes).is_err() {
            let _ = self.hub.send(Came::Adapter(number, None));
        }
    }

    fn open(&mut self, number: usize, to: To) {
        let way = match to {
            To::ServerOf(by) => self.open.get(&by).and_then(|(_, port)| port.clone()).map(|port| Way::Server(port, None)).ok_or_else(|| "it has no server".to_owned()),
            To::Adapter(other) => {
                let mut process = crate::process::hidden(&other.command);
                if let Some(folder) = &other.folder {
                    process.current_dir(folder);
                }
                let started = Way::start(process, &other.arguments, number, &self.hub);
                started.map_err(|why| format!("{}: {why}", other.command)).map(|(child, way)| {
                    self.children.extend(child);
                    way
                })
            }
        };
        match way {
            Ok(way) => self.connect(number, way),
            Err(why) => {
                let _ = self.hub.send(Came::Adapter(number, Some(wrote("stderr", &format!("Can't start the debugger: {why}\n")))));
                let _ = self.hub.send(Came::Adapter(number, None));
            }
        }
    }

    /// Carries out what is to be sent. False when the client is gone.
    fn send(&mut self, out: Vec<Out>, client: &Sender<Vec<u8>>) -> bool {
        for one in out {
            match one {
                Out::Client(message) => {
                    let framed = crate::framing::encode_framed_message(&message);
                    if framed.is_ok_and(|framed| client.send(framed).is_err()) {
                        return false;
                    }
                }
                Out::Adapter(number, message) => {
                    if let Some((messages, _)) = self.open.get(&number) {
                        let _ = messages.send(message);
                    }
                }
                Out::Open(number, to) => self.open(number, to),
                // Its thread closes the connection when nothing is left to send.
                Out::Close(number) => drop(self.open.remove(&number)),
            }
        }
        true
    }

    fn run(mut self, mut joined: Joined, came: &Receiver<Came>, client: &Sender<Vec<u8>>) {
        for one in came {
            let out = match one {
                Came::Client(Some(message)) => joined.from_client(message),
                Came::Adapter(number, Some(message)) => joined.from_adapter(number, message),
                Came::Client(None) | Came::Adapter(FIRST, None) => break,
                Came::Adapter(number, None) => {
                    let mut out = Vec::new();
                    joined.gone(number, &mut out);
                    out
                }
            };
            if !self.send(out, client) {
                break;
            }
        }
        for one in joined.leave() {
            if let Out::Adapter(number, message) = one
                && let Some((messages, _)) = self.open.get(&number)
            {
                let _ = messages.send(message);
            }
        }
        self.open.clear();
        let until = Instant::now() + LEAVES_WITHIN;
        for child in &mut self.children {
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl DebugSession {
    /// Starts an adapter that is a server, or one with the programs of others, and puts all of the sessions together to one.
    pub(crate) fn start_joined(process: Command, arguments: &[String], terminate: bool, others: Vec<Beside>) -> io::Result<Self> {
        let (hub, came) = mpsc::channel();
        let (to_client, messages) = mpsc::channel();
        let output = ToHub { hub: hub.clone(), held: Vec::new() };
        let (child, way) = Way::start(process, arguments, FIRST, &hub)?;
        let joined = Joined::new(matches!(way, Way::Server(..)), others);
        let mut all = Hub { hub, open: HashMap::new(), children: Vec::new() };
        thread::Builder::new().name("debug-server".into()).spawn(move || {
            all.connect(FIRST, way);
            all.run(joined, &came, &to_client);
        })?;
        Ok(Self::over(FromHub { messages, held: io::Cursor::default() }, output, child, terminate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(seq: i64, command: &str, arguments: Value) -> Value {
        json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments })
    }

    fn event(name: &str, body: Value) -> Value {
        json!({ "seq": 1, "type": "event", "event": name, "body": body })
    }

    /// Answers a request that went to the adapter.
    fn answer(joined: &mut Joined, out: &[Out], command: &str, body: Value) -> Vec<Out> {
        let (link, seq) = asked(out, command).unwrap_or_else(|| panic!("no {command} in {out:?}"));
        joined.from_adapter(link, json!({ "seq": 1, "type": "response", "request_seq": seq, "success": true, "command": command, "body": body }))
    }

    fn asked(out: &[Out], command: &str) -> Option<(usize, i64)> {
        out.iter().rev().find_map(|one| match one {
            Out::Adapter(link, message) if message["command"] == command && message["type"] == "request" => Some((*link, message["seq"].as_i64()?)),
            _ => None,
        })
    }

    fn told(out: &[Out]) -> Vec<&Value> {
        out.iter().filter_map(|one| if let Out::Client(message) = one { Some(message) } else { None }).collect()
    }

    /// A program with one process, whose breakpoint is in line 4.
    fn begun() -> Joined {
        let mut joined = Joined::new(true, Vec::new());
        let out = joined.from_client(request(1, "initialize", json!({ "adapterID": "pwa-node" })));
        assert_eq!(told(&answer(&mut joined, &out, "initialize", json!({ "supportsConfigurationDoneRequest": true })))[0]["request_seq"], 1);
        joined.from_client(request(2, "launch", json!({ "program": "a.js" })));
        assert_eq!(told(&joined.from_adapter(FIRST, event("initialized", json!({}))))[0]["event"], "initialized");
        let stops = json!({ "source": { "path": "A.js" }, "breakpoints": [{ "line": 4 }] });
        let out = joined.from_client(request(3, "setBreakpoints", stops));
        let out = answer(&mut joined, &out, "setBreakpoints", json!({ "breakpoints": [{ "id": 1, "verified": false, "message": "breakpoint.provisionalBreakpoint" }] }));
        assert_eq!(told(&out)[0]["body"], json!({ "breakpoints": [{ "id": 1, "verified": false, "line": 4 }] }));
        joined.from_client(request(4, "configurationDone", json!({})));
        opens(&mut joined, FIRST, 1);
        joined
    }

    fn opens(joined: &mut Joined, by: usize, number: usize) {
        let out = joined.from_adapter(by, json!({ "seq": 9, "type": "request", "command": "startDebugging", "arguments": { "request": "launch", "configuration": { "__pendingTargetId": "x" } } }));
        assert!(out.contains(&Out::Open(number, To::ServerOf(by))), "{out:?}");
        let out = answer(joined, &out, "initialize", json!({}));
        assert!(matches!(&out[..], [Out::Adapter(link, launch)] if *link == number && launch["arguments"]["__pendingTargetId"] == "x"));
        let out = joined.from_adapter(number, event("initialized", json!({})));
        assert_eq!(asked(&out, "configurationDone").map(|(link, _)| link), Some(number));
        let out = answer(joined, &out, "setBreakpoints", json!({ "breakpoints": [{ "id": 1, "verified": false }] }));
        assert!(out.is_empty(), "{out:?}");
        assert!(joined.from_adapter(number, event("initialized", json!({}))).is_empty(), "it has its breakpoints");
        joined.from_adapter(number, event("thread", json!({ "reason": "started", "threadId": number - 1 })));
    }

    #[test]
    fn a_process_of_the_program_is_part_of_its_session() {
        let mut joined = begun();
        let out = joined.from_adapter(1, event("breakpoint", json!({ "reason": "changed", "breakpoint": { "id": 1, "verified": true, "line": 4 } })));
        assert_eq!(told(&out)[0]["body"]["breakpoint"], json!({ "id": 1, "verified": true, "line": 4 }));
        let out = joined.from_adapter(1, event("stopped", json!({ "reason": "breakpoint", "threadId": 0, "hitBreakpointIds": [1] })));
        // The first thread of js-debug has the number 0, which other adapters never use.
        let thread = told(&out)[0]["body"]["threadId"].as_i64().expect("a thread");
        assert_eq!(thread, 1);
        let out = joined.from_client(request(5, "stackTrace", json!({ "threadId": thread })));
        assert!(matches!(&out[..], [Out::Adapter(1, asked)] if asked["arguments"]["threadId"] == 0));
        let out = answer(&mut joined, &out, "stackTrace", json!({ "stackFrames": [{ "id": 17, "source": { "sourceReference": 0 } }] }));
        let frame = told(&out)[0]["body"]["stackFrames"][0].clone();
        assert_eq!((frame["id"].as_i64(), frame["source"]["sourceReference"].as_i64()), (Some(17 * 256 + 1), Some(0)));
        let out = joined.from_client(request(6, "scopes", json!({ "frameId": frame["id"] })));
        assert!(matches!(&out[..], [Out::Adapter(1, asked)] if asked["arguments"]["frameId"] == 17));
    }

    #[test]
    fn two_processes_answer_together_and_one_that_stands_is_not_forgotten() {
        let mut joined = begun();
        opens(&mut joined, 1, 2);
        let out = joined.from_client(request(5, "threads", json!({})));
        let of = |link: usize| out.iter().find_map(|one| if let Out::Adapter(to, message) = one { (*to == link).then(|| message["seq"].clone()) } else { None }).expect("asked");
        let threads = |link: usize| json!({ "seq": 1, "type": "response", "request_seq": of(link), "success": true, "command": "threads", "body": { "threads": [{ "id": link - 1, "name": "p" }] } });
        assert!(joined.from_adapter(1, threads(1)).is_empty());
        let all = joined.from_adapter(2, threads(2));
        assert_eq!(told(&all)[0]["body"]["threads"], json!([{ "id": 1, "name": "p" }, { "id": 256 + 2, "name": "p" }]));

        joined.from_adapter(1, event("stopped", json!({ "reason": "pause", "threadId": 0 })));
        joined.from_adapter(2, event("stopped", json!({ "reason": "breakpoint", "threadId": 1 })));
        let out = joined.from_adapter(2, event("continued", json!({ "threadId": 1 })));
        assert_eq!((told(&out)[0]["event"].as_str(), told(&out)[0]["body"]["threadId"].as_i64()), (Some("stopped"), Some(1)));
        let out = joined.from_adapter(1, event("continued", json!({ "threadId": 0 })));
        assert_eq!(told(&out)[0]["event"], "continued");
        // One of the two ends, and the program goes on.
        let out = joined.from_adapter(2, event("terminated", json!({})));
        assert!(out.contains(&Out::Close(2)) && told(&out).iter().all(|message| message["event"] == "thread"), "{out:?}");
        let out = joined.from_adapter(FIRST, event("output", json!({ "category": "stderr", "output": "Process exited with code 3\r\n" })));
        assert_eq!((told(&out)[0]["event"].as_str(), told(&out)[0]["body"]["exitCode"].as_i64()), (Some("exited"), Some(3)));
        assert_eq!(told(&joined.from_adapter(FIRST, event("terminated", json!({}))))[0]["event"], "terminated");
    }

    #[test]
    fn a_page_joins_the_session_of_its_server() {
        let mut joined = begun();
        let page = json!({ "request": "launch", "configuration": { "type": "pwa-chrome", "url": "http://localhost:5173/" } });
        let out = joined.from_client(request(5, "startDebugging", page.clone()));
        assert!(out.contains(&Out::Open(2, To::ServerOf(FIRST))) && told(&out)[0]["success"] == true, "{out:?}");
        let out = answer(&mut joined, &out, "initialize", json!({}));
        assert_eq!(asked(&out, "launch").map(|(link, _)| link), Some(2));
        let out = joined.from_adapter(2, event("initialized", json!({})));
        assert_eq!(asked(&out, "setBreakpoints").map(|(link, _)| link), Some(2), "the browser has the breakpoints too");
        opens(&mut joined, 2, 3);
        let out = joined.from_adapter(3, event("stopped", json!({ "reason": "breakpoint", "threadId": 0 })));
        assert_eq!(told(&out)[0]["body"]["threadId"], 3);
        // The browser is closed, and the server goes on.
        joined.from_adapter(3, event("terminated", json!({})));
        let out = joined.from_adapter(2, event("terminated", json!({})));
        assert!(out.contains(&Out::Close(2)) && told(&out).iter().all(|message| message["event"] != "terminated"), "{out:?}");

        let out = joined.from_client(request(6, "startDebugging", page));
        let out = answer(&mut joined, &out, "initialize", json!({}));
        let (link, seq) = asked(&out, "launch").expect("a launch");
        let failed = json!({ "seq": 1, "type": "response", "request_seq": seq, "success": false, "command": "launch", "body": { "error": { "format": "no browser" } } });
        let out = joined.from_adapter(link, failed);
        assert!(told(&out)[0]["body"]["output"].as_str().is_some_and(|text| text.contains("no browser")) && out.contains(&Out::Close(link)), "{out:?}");
    }

    #[test]
    fn a_program_of_another_adapter_is_in_the_same_session() {
        let api = Beside { name: "api".into(), command: "python".into(), arguments: vec!["-m".into(), "debugpy.adapter".into()], folder: None, kind: "debugpy".into(), launch: json!({ "module": "uvicorn" }) };
        let mut joined = Joined::new(true, vec![api.clone()]);
        let out = joined.from_client(request(1, "initialize", json!({ "adapterID": "pwa-node" })));
        answer(&mut joined, &out, "initialize", json!({}));
        let out = joined.from_client(request(2, "launch", json!({ "program": "a.js" })));
        assert!(out.iter().any(|one| matches!(one, Out::Open(1, To::Adapter(other)) if other.name == "api" && other.launch.is_null())), "{out:?}");
        assert!(out.iter().any(|one| matches!(one, Out::Adapter(1, hello) if hello["arguments"]["adapterID"] == "debugpy")));
        let out = answer(&mut joined, &out, "initialize", json!({}));
        assert!(matches!(&out[..], [Out::Adapter(1, launch)] if launch["arguments"] == api.launch), "{out:?}");
        let stops = json!({ "source": { "path": "main.py" }, "breakpoints": [{ "line": 7 }] });
        joined.from_client(request(3, "setBreakpoints", stops));
        let out = joined.from_adapter(1, event("initialized", json!({})));
        assert_eq!(asked(&out, "setBreakpoints").map(|(link, _)| link), Some(1));
        assert_eq!(asked(&out, "configurationDone").map(|(link, _)| link), Some(1));

        let out = joined.from_client(request(4, "threads", json!({})));
        let out = answer(&mut joined, &out, "threads", json!({ "threads": [{ "id": 5, "name": "MainThread" }] }));
        assert_eq!(told(&out)[0]["body"]["threads"], json!([{ "id": 5 * 256 + 1, "name": "api: MainThread" }]));
        joined.from_adapter(1, event("stopped", json!({ "reason": "breakpoint", "threadId": 5 })));
        // debugpy doesn't say again that the program goes on.
        let out = joined.from_client(request(5, "continue", json!({ "threadId": 5 * 256 + 1 })));
        let out = answer(&mut joined, &out, "continue", json!({}));
        assert_eq!(told(&out).iter().map(|message| message["type"].as_str().unwrap_or_default()).collect::<Vec<_>>(), ["response", "event"]);
        assert!(joined.standing.is_empty());

        assert!(joined.from_adapter(1, event("output", json!({ "output": "Listening on " }))).is_empty());
        let out = joined.from_adapter(1, event("output", json!({ "category": "stderr", "output": "http://127.0.0.1:8000\nready\nw" })));
        assert_eq!(told(&out)[0]["body"], json!({ "category": "stderr", "output": "api | Listening on http://127.0.0.1:8000\napi | ready\n" }));
        let out = joined.from_adapter(FIRST, event("output", json!({ "output": "VITE" })));
        assert_eq!(told(&out)[0]["body"]["output"], "VITE", "the first one keeps its lines");

        // It ends alone, and what is left ends with the first one.
        let out = joined.from_adapter(1, event("exited", json!({ "exitCode": 3 })));
        assert_eq!(told(&out)[0]["body"]["output"], "api exited with code 3\n");
        let out = joined.from_adapter(1, event("terminated", json!({})));
        assert_eq!(told(&out)[0]["body"]["output"], "api | w\n", "what it wrote last");
        assert!(!told(&out).iter().any(|message| message["event"] == "terminated"));
        assert!(joined.leave().is_empty());
    }

    #[test]
    fn the_first_program_may_be_one_without_a_server() {
        let mut joined = Joined::new(false, Vec::new());
        let out = joined.from_client(request(1, "initialize", json!({ "adapterID": "debugpy" })));
        answer(&mut joined, &out, "initialize", json!({}));
        joined.from_adapter(FIRST, event("initialized", json!({})));
        let out = joined.from_client(request(2, "setBreakpoints", json!({ "source": { "path": "a.py" }, "breakpoints": [{ "line": 1 }] })));
        assert_eq!(out.len(), 1, "it is asked once: {out:?}");
        let out = joined.from_client(request(3, "stackTrace", json!({ "threadId": 256 })));
        assert!(matches!(&out[..], [Out::Adapter(FIRST, asked)] if asked["arguments"]["threadId"] == 1), "{out:?}");
        joined.from_adapter(FIRST, event("exited", json!({ "exitCode": 2 })));
        let out = joined.from_adapter(FIRST, event("terminated", json!({})));
        assert_eq!(told(&out).len(), 1, "the exit is told once: {out:?}");
    }

    #[test]
    fn a_question_to_a_process_that_ends_is_answered() {
        let mut joined = begun();
        joined.from_client(request(5, "evaluate", json!({ "expression": "a", "frameId": 257 })));
        let out = joined.from_adapter(1, event("terminated", json!({})));
        assert!(told(&out).iter().any(|message| message["request_seq"] == 5 && message["success"] == false), "{out:?}");
        // Without a process there are no threads, and nobody waits for them.
        assert_eq!(told(&joined.from_client(request(6, "threads", json!({}))))[0]["body"], json!({ "threads": [] }));
    }

    #[test]
    fn what_is_written_in_pieces_arrives_whole() {
        let (hub, came) = mpsc::channel();
        let mut to = ToHub { hub, held: Vec::new() };
        let framed = crate::framing::encode_framed_message(&json!({ "text": "zwei Wörter" })).expect("framed");
        for piece in [framed.clone(), framed].concat().chunks(5) {
            to.write_all(piece).expect("written");
        }
        drop(to);
        let all: Vec<Option<Value>> = came.iter().map(|one| if let Came::Client(message) = one { message } else { None }).collect();
        assert_eq!(all, [Some(json!({ "text": "zwei Wörter" })), Some(json!({ "text": "zwei Wörter" })), None]);
        assert_eq!((port_in("Debug server listening at 127.0.0.1:64917\n"), port_in("Debug server listening at ::1:80"), port_in("hello")), (Some(64917), Some(80), None));
    }
}
