//! Port of `Horizon.Testing/Host/CheckReport.cs`, `Host/CheckLog.cs` and `ISelfCheck` (`Host/TestDefinition.cs`).
//!
//! A check scene counts what it checked and says when it is done ([`CheckTally`]). The host judges it, takes the
//! names of the passed, failed and skipped checks the scene noted in [`CheckLog`], and adds a [`CheckOutcome`] to the
//! [`CheckReport`], which is written as text to read and JSON for a script.
//!
//! The report is written out by `finish` of a native run (the browser has no command line to ask for it and no process
//! to leave with a status), so on `wasm32` what only that reads is not used.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::fmt::Write as _;
use std::sync::Mutex;

/// How far a check scene is (C# `ISelfCheck`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckTally {
    /// Whether it has checked everything it was going to.
    pub finished: bool,
    /// How many checks it made.
    pub count: usize,
    /// How many of them did not hold.
    pub failed: usize,
    /// How many it left out because the platform cannot do what they check. Never part of `count`.
    pub skipped: usize,
}

#[derive(Default)]
struct LogState {
    observations: Vec<String>,
    passes: Vec<String>,
    failed: Vec<String>,
    skipped: Vec<String>,
}

static LOG: Mutex<LogState> = Mutex::new(LogState {
    observations: Vec::new(),
    passes: Vec::new(),
    failed: Vec::new(),
    skipped: Vec::new(),
});

/// Retain individual outcomes, including repeated assertions of the same name (C# `CheckLog`).
pub struct CheckLog;

impl CheckLog {
    fn state() -> std::sync::MutexGuard<'static, LogState> {
        LOG.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Informational measurements are never counted as assertions.
    pub fn observe(value: String) {
        println!("[Observation] {value}");
        Self::state().observations.push(value);
    }

    /// A check that did not hold, by the name it was made with.
    pub fn failed(title: &str, name: &str) {
        Self::state().failed.push(format!("{title}: {name}"));
    }

    /// A check that was not made, and why. Never counted as passing or failing.
    pub fn skipped(title: &str, name: &str, why: &str) {
        println!("[{title}] skipped: {name}, {why}");
        Self::state()
            .skipped
            .push(format!("{title}: {name} ({why})"));
    }

    /// Everything noted since the last time, which leaves the log empty for the next check.
    pub fn take() -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
        let mut state = Self::state();
        (
            std::mem::take(&mut state.observations),
            std::mem::take(&mut state.passes),
            std::mem::take(&mut state.failed),
            std::mem::take(&mut state.skipped),
        )
    }
}

/// A checklist for scenes that check the engine does what it says without needing a pointer (C# `TestChecks`).
/// Every check is a name and whether it held. It is printed the moment it is made and kept for the scene to put
/// on screen.
#[derive(Clone, Debug)]
pub struct TestChecks {
    title: String,
    results: Vec<(String, bool)>,
    skipped: usize,
}

impl TestChecks {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            results: Vec::new(),
            skipped: 0,
        }
    }

    /// Notes how a check went. A check that cannot be evaluated is reported as `false` by its caller.
    pub fn check(&mut self, name: &str, passed: bool) {
        self.results.push((name.to_owned(), passed));
        println!(
            "[{}] {}: {name}",
            self.title,
            if passed { "pass" } else { "FAIL" }
        );
        if passed {
            CheckLog::state()
                .passes
                .push(format!("{}: {name}", self.title));
        } else {
            CheckLog::failed(&self.title, name);
        }
    }

    /// A check that cannot be made here, said with why. Neither passed nor failed and not counted.
    pub fn skip(&mut self, name: &str, why: &str) {
        self.skipped += 1;
        CheckLog::skipped(&self.title, name, why);
    }

    pub fn passed(&self) -> usize {
        self.results.iter().filter(|(_, passed)| *passed).count()
    }

    pub fn count(&self) -> usize {
        self.results.len()
    }

    pub fn failed(&self) -> usize {
        self.count() - self.passed()
    }

    pub fn report(&self) {
        println!(
            "[{}] {} of {} checks passed.",
            self.title,
            self.passed(),
            self.count()
        );
    }

    pub fn tally(&self, finished: bool) -> CheckTally {
        CheckTally {
            finished,
            count: self.count(),
            failed: self.failed(),
            skipped: self.skipped,
        }
    }
}

/// How one check scene went in a run of every check (C# `CheckOutcome`).
#[derive(Clone, Debug, PartialEq)]
pub struct CheckOutcome {
    pub id: String,
    pub count: usize,
    pub failed: usize,
    pub skipped: usize,
    pub seconds: f64,
    pub observations: Vec<String>,
    pub passes: Vec<String>,
    pub failures: Vec<String>,
    pub skips: Vec<String>,
    pub note: Option<String>,
}

impl CheckOutcome {
    pub fn passed(&self) -> usize {
        self.count.saturating_sub(self.failed)
    }
}

/// Every check scene of a run, in the order they ran, as text to read and JSON for a script (C# `CheckReport`).
#[derive(Clone, Debug)]
pub struct CheckReport {
    pub platform: String,
    pub seed: u64,
    /// When the run started, as seconds since the Unix epoch. `None` where the platform has no clock to ask.
    pub started: Option<u64>,
    outcomes: Vec<CheckOutcome>,
}

impl CheckReport {
    pub fn new(platform: impl Into<String>, seed: u64) -> Self {
        Self {
            platform: platform.into(),
            seed,
            started: unix_seconds(),
            outcomes: Vec::new(),
        }
    }

    pub fn add(&mut self, outcome: CheckOutcome) {
        self.outcomes.push(outcome);
    }

    pub fn count(&self) -> usize {
        self.outcomes.iter().map(|o| o.count).sum()
    }

    pub fn failed(&self) -> usize {
        self.outcomes.iter().map(|o| o.failed).sum()
    }

    pub fn skipped(&self) -> usize {
        self.outcomes.iter().map(|o| o.skipped).sum()
    }

    pub fn passed(&self) -> usize {
        self.count().saturating_sub(self.failed())
    }

    /// A line a check scene, the failures and skips under it, and the totals last.
    pub fn to_text(&self) -> String {
        let mut text = format!(
            "Horizon.Testing checks on {}, seed {}",
            self.platform, self.seed
        );
        match self.started {
            Some(seconds) => {
                let _ = write!(text, ", started at unix time {seconds}");
            }
            None => text.push_str(", start time unknown here"),
        }
        text.push('\n');
        for outcome in &self.outcomes {
            let _ = write!(
                text,
                "{} {}, {} of {} held",
                if outcome.failed == 0 { "PASS" } else { "FAIL" },
                outcome.id,
                outcome.passed(),
                outcome.count
            );
            if outcome.skipped > 0 {
                let _ = write!(text, ", {} skipped", outcome.skipped);
            }
            let _ = write!(text, ", {:.1} s", outcome.seconds);
            if let Some(note) = &outcome.note {
                let _ = write!(text, ", {note}");
            }
            text.push('\n');
            for observation in &outcome.observations {
                let _ = writeln!(text, "    observation: {observation}");
            }
            for failure in &outcome.failures {
                let _ = writeln!(text, "    failed  {failure}");
            }
            for skip in &outcome.skips {
                let _ = writeln!(text, "    skipped {skip}");
            }
        }
        let _ = writeln!(
            text,
            "{} of {} checks passed, {} failed, {} skipped",
            self.passed(),
            self.count(),
            self.failed(),
            self.skipped()
        );
        text
    }

    /// The same as JSON, with the keys the C# report has.
    pub fn to_json(&self) -> String {
        let mut json = String::from("{\n");
        let _ = writeln!(json, "  \"platform\": {},", quote(&self.platform));
        let _ = writeln!(json, "  \"seed\": \"{}\",", self.seed);
        match self.started {
            Some(seconds) => {
                let _ = writeln!(json, "  \"started\": {seconds},");
            }
            None => json.push_str("  \"started\": null,\n"),
        }
        let _ = writeln!(json, "  \"count\": {},", self.count());
        let _ = writeln!(json, "  \"passed\": {},", self.passed());
        let _ = writeln!(json, "  \"failed\": {},", self.failed());
        let _ = writeln!(json, "  \"skipped\": {},", self.skipped());
        json.push_str("  \"checks\": [");
        for (i, outcome) in self.outcomes.iter().enumerate() {
            json.push_str(if i == 0 { "\n    {\n" } else { ",\n    {\n" });
            let _ = writeln!(json, "      \"id\": {},", quote(&outcome.id));
            let _ = writeln!(json, "      \"count\": {},", outcome.count);
            let _ = writeln!(json, "      \"passed\": {},", outcome.passed());
            let _ = writeln!(json, "      \"failed\": {},", outcome.failed);
            let _ = writeln!(json, "      \"skipped\": {},", outcome.skipped);
            let _ = writeln!(
                json,
                "      \"seconds\": {},",
                (outcome.seconds * 100.0).round() / 100.0
            );
            if let Some(note) = &outcome.note {
                let _ = writeln!(json, "      \"note\": {},", quote(note));
            }
            let _ = writeln!(
                json,
                "      \"observations\": {},",
                string_array(&outcome.observations)
            );
            let _ = writeln!(json, "      \"passes\": {},", string_array(&outcome.passes));
            let _ = writeln!(
                json,
                "      \"failures\": {},",
                string_array(&outcome.failures)
            );
            let _ = writeln!(json, "      \"skips\": {}", string_array(&outcome.skips));
            json.push_str("    }");
        }
        json.push_str(if self.outcomes.is_empty() {
            "]\n}\n"
        } else {
            "\n  ]\n}\n"
        });
        json
    }
}

fn string_array(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|s| quote(s)).collect();
    format!("[{}]", inner.join(", "))
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn unix_seconds() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

#[cfg(target_arch = "wasm32")]
fn unix_seconds() -> Option<u64> {
    None
}

static FINAL: Mutex<Option<CheckReport>> = Mutex::new(None);

/// Hands the finished report of a run to `main`, which writes it and leaves with the number that failed.
pub fn publish_final(report: CheckReport) {
    *FINAL.lock().unwrap_or_else(|p| p.into_inner()) = Some(report);
}

/// What [`publish_final`] was given, once.
pub fn take_final() -> Option<CheckReport> {
    FINAL.lock().unwrap_or_else(|p| p.into_inner()).take()
}
