//! Runs one test of the scripts in its scene, without a window: `--scene FILE --scene-test NAME`.
//!
//! `hidl test` starts it and reads its standard output, which has one line of JSON when the test begins and one when it is
//! over. What the game prints goes to standard error. With `--dap` a debugger started it instead, and standard output has
//! nothing but the messages for that.

use std::{
    cell::RefCell,
    error::Error,
    io::Write,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

use horizon::{
    GameEngine,
    gameplay::{GameplayHost, TestEnd},
};
use serde_json::{Value, json};

/// Chance gives the same row of numbers in every run of a test.
pub const SEED: i64 = 20_261_226;

/// Runs the test that the host was given, until it is over or `limit` is. That counts the time of the game, so that a slow
/// computer gives the same answer as a fast one, and beside it that of the computer, for a loop that never lets a tick end.
/// Somebody who debugs it may take as long as they want.
pub fn run(engine: &mut GameEngine, host: &Rc<RefCell<GameplayHost>>, limit: Duration, is_debugged: bool) -> Result<(), Box<dyn Error>> {
    crate::game::LISTENER.get_or_init(|| |text| {
        eprint!("{text}");
        true
    });
    #[cfg(feature = "nanite")]
    crate::wait_for_models(engine);
    #[cfg(feature = "nanite")]
    let mut scene = engine.scenes.generation;
    if !is_debugged {
        say(&json!({ "began": true }))?;
    }
    let stop = host.borrow().vm().cancellation();
    // Dropped with the end of the test, which ends the thread.
    let (_running, is_over) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if !is_debugged && is_over.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
            stop.cancel();
        }
    });
    let (began, mut ticks, mut time) = (Instant::now(), 0u64, 0.0f64);
    let end = loop {
        // Another scene may have ticks of another length.
        let length = 1.0 / f64::from(engine.config.physics_hz);
        let step = (length as f32).next_up();
        engine.config.max_delta = step;
        engine.tick(step);
        if is_debugged && !engine.exiting() && (engine.scenes.is_held() || host.borrow().is_stopped()) {
            // The tick isn't over. Each turn asks the debugger whether it goes on.
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        (ticks, time) = (ticks + 1, time + length);
        let end = engine.scenes.world_mut().and_then(|world| host.borrow_mut().test_end(world));
        if let Some(end) = end {
            break end;
        }
        let failed = |why: String, at| TestEnd::Failed { why, at };
        if engine.exiting() {
            break failed("the game ended before the test was over".into(), None);
        }
        if time >= limit.as_secs_f64() {
            break failed(late(limit, "it waits"), host.borrow().test_waits_at());
        }
        if !is_debugged && began.elapsed() >= limit {
            break failed(late(limit, &format!("and {time:.1} s of the game went by in that time")), host.borrow().test_waits_at());
        }
        #[cfg(feature = "nanite")]
        if std::mem::replace(&mut scene, engine.scenes.generation) != engine.scenes.generation {
            crate::wait_for_models(engine);
        }
    };
    let place = |at: Option<(String, usize)>| at.map_or(Value::Null, |(file, line)| json!({ "file": file, "line": line }));
    let (result, reason, at) = match end {
        TestEnd::Passed => ("passed", Value::Null, Value::Null),
        TestEnd::Failed { why, at } => ("failed", why.into(), place(at)),
        TestEnd::Stopped { at } => ("failed", late(limit, "it runs").into(), place(at)),
    };
    if is_debugged {
        let place = at["file"].as_str().map(|file| format!(" at {file}:{}", at["line"])).unwrap_or_default();
        let how = match &reason {
            Value::Null => format!("The test passed after {ticks} ticks."),
            reason => format!("The test failed{place}: {}", reason.as_str().unwrap_or_default()),
        };
        crate::dap::end_with(i32::from(result != "passed"), Some(&how));
    } else {
        say(&json!({ "result": result, "ticks": ticks, "reason": reason, "at": at }))?;
    }
    // Nothing of this game is kept, and to take a large one apart would take longer than some tests do.
    std::process::exit(i32::from(result != "passed"))
}

fn late(limit: Duration, does: &str) -> String {
    format!("not done after {} s, {does}", limit.as_secs_f64())
}

fn say(line: &Value) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}
