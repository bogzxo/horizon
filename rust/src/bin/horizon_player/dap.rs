//! `--dap`: a debugger that started the game itself, as VS Code does, and speaks with it over standard input and
//! output. To the game it is the debugger that Hex has at the other end of its bridge.
//!
//! What the scripts print goes to the debugger too, because standard output has nothing but its messages.

use horizon::{
    bridge::{
        self, MemoryLink,
        json::{Value, json},
    },
    core::logging::{FnSink, Logger, logger, set_logger},
};
use std::{
    io::{self, Write},
    sync::{Arc, Mutex, OnceLock, PoisonError},
    thread::{Builder, JoinHandle},
    time::Duration,
};

/// Set as soon as there is a debugger, with what waits for its answers.
static HERE: OnceLock<Mutex<Option<(MemoryLink, JoinHandle<()>)>>> = OnceLock::new();

fn tell(message: &Value) {
    let body = message.to_string();
    let mut out = io::stdout().lock();
    // Without a reader there is nobody left who could be told so.
    let _ = write!(out, "Content-Length: {}\r\n\r\n{body}", body.len()).and_then(|()| out.flush());
}

/// What the engine says about itself goes to standard error, or it would stand between two messages.
fn log_beside() {
    let beside = Logger::new();
    beside.set_min_level(logger().min_level());
    beside.add_sink(Arc::new(FnSink(|record| {
        let _ = writeln!(io::stderr().lock(), "{}", record.format_text());
    })));
    set_logger(Arc::new(beside));
}

/// The game's end of the link. It closes when the debugger closes standard input. This comes before anything of the
/// game is read, so that the debugger hears what is wrong with it.
pub fn link() -> io::Result<MemoryLink> {
    log_beside();
    crate::game::LISTENER.get_or_init(|| print);
    let (game, mut debugger) = MemoryLink::pair();
    let (_, _, mut requests) = bridge::debug::over(debugger.clone());
    let end = debugger.clone();
    Builder::new()
        .name("debugger's requests".into())
        .spawn(move || {
            if let Err(why) = io::copy(&mut io::stdin().lock(), &mut requests) {
                eprintln!("horizon-player: {why}");
            }
            end.close();
        })?;
    let link = game.clone();
    let answers = Builder::new()
        .name("answers to the debugger".into())
        .spawn(move || {
            loop {
                debugger.wait_readable(Duration::from_secs(60));
                match debugger.try_read_message() {
                    Ok(Some(message)) => {
                        if let Some(packet) = bridge::debug::packet(&message) {
                            tell(packet);
                        }
                    }
                    Ok(None) if !debugger.is_closed() => {}
                    _ => return,
                }
            }
        })?;
    HERE.get_or_init(|| Mutex::new(Some((link, answers))));
    Ok(game)
}

/// What a script printed. False if no debugger is there to show it.
fn print(text: &str) -> bool {
    let here = HERE.get().is_some();
    if here && !text.is_empty() {
        let body = json!({ "category": "stdout", "output": text });
        tell(&json!({ "type": "event", "seq": 0, "event": "output", "body": body }));
    }
    here
}

/// Something about the game that whoever looks at the debugger should know.
pub fn warn(text: &str) {
    if HERE.get().is_some() {
        let body = json!({ "category": "stderr", "output": format!("{text}\n") });
        tell(&json!({ "type": "event", "seq": 0, "event": "output", "body": body }));
    }
}

/// The last words of a game that ends, with what went wrong.
pub fn end(why: Option<&str>) {
    end_with(i32::from(why.is_some()), why);
}

/// The same with the code that the program ends with.
pub fn end_with(code: i32, why: Option<&str>) {
    if let Some(here) = HERE.get() {
        // The answers that are still on their way come first.
        let answers = here.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some((link, answers)) = answers {
            link.close();
            let _ = answers.join();
        }
        if let Some(why) = why {
            warn(why);
        }
        tell(
            &json!({ "type": "event", "seq": 0, "event": "exited", "body": { "exitCode": code } }),
        );
        tell(&json!({ "type": "event", "seq": 0, "event": "terminated" }));
    }
}
