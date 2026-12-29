//! Reverse execution and time travel of a debug adapter that offers them, the Debug Adapter Protocol's
//! `stepBack` and `reverseContinue` and the HIDL v1 adapter's extensions: `hidl/timeline` (where the
//! session is, whether it can go back, the snapshot ring and where history forked), `hidl/jumpToTick`,
//! `hidl/fixAndResume`, `hidl/patch` and `hidl/abandon`.
//!
//! None of it is guessed: an adapter that does not say `supportsStepBack` is never sent a reverse
//! request ([`DebugClient::can_step_back`]), and the HIDL requests are only made of an adapter of the
//! HIDL kind ([`DebugClient::is_hidl`]). A request an adapter refuses comes back as
//! [`DebugAnswer::Failed`] with its message (a fix that does not compile says why there), and the
//! session stays where it was.
//!
//! The shapes are those of `hidl-debug` (`dap/history.rs`, `describe`): every field the adapter may
//! leave out is `Option` or defaulted here, and a field this client does not know is ignored.

use serde_json::{Value, json};

use super::{DebugAnswer, DebugClient, DebugRequestId, DebugState, Kind};

/// The adapter kind (`adapterID` of `initialize`) of the HIDL debug adapter.
pub const HIDL_KIND: &str = "hidl";

/// The most ticks of the snapshot ring asked for in one page (the adapter's own limit is 128).
pub const MOST_TIMELINE_PAGE: u32 = 128;

/// Where history forked: a `kind` of `diverged` (an effect the recording lacks, or a state digest that
/// differs) or `reload` (code swapped in at a boundary).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimelineMarker {
    pub tick: u64,
    pub step: u64,
    pub sequence: u64,
    pub kind: String,
    pub detail: String,
}

impl TimelineMarker {
    /// Code was swapped in here (fix-and-resume, hot reload).
    pub fn is_reload(&self) -> bool {
        self.kind.eq_ignore_ascii_case("reload")
    }

    /// The run stopped matching its recording here.
    pub fn is_divergence(&self) -> bool {
        self.kind.eq_ignore_ascii_case("diverged")
    }
}

/// One retained tick of the snapshot ring, and the position in the recording's effects it was taken at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimelineTick {
    pub tick: u64,
    pub effects: u64,
}

/// Whether the session can go back, and how far.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimelineReverse {
    pub available: bool,
    /// It can cross ticks (a host controller drives it) and not only the entry it is in.
    pub across_ticks: bool,
    /// Why it cannot, when it cannot.
    pub reason: Option<String>,
}

/// One tier of the retention policy: a snapshot every `every` ticks while it is at most `span` ticks old.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimelineTier {
    pub every: u64,
    pub span: u64,
}

/// What the snapshot ring holds and what it cost.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimelineRing {
    pub entries: u64,
    pub oldest: Option<u64>,
    pub newest: Option<u64>,
    pub pages: u64,
    pub unique_pages: u64,
    pub shared_pages: u64,
    pub retained_bytes: u64,
    pub copied_bytes: u64,
    pub captures: u64,
    pub evicted: u64,
    pub forks: u64,
    pub gaps: u64,
    pub capture_micros: u64,
    pub last_capture_micros: u64,
}

/// What `hidl/timeline` answers: the position, and when there is a ring, its policy, footprint, the
/// markers and one page of retained ticks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DebugTimeline {
    /// A ring of snapshots exists (else only the position and `reverse` are given).
    pub enabled: bool,
    pub tick: u64,
    pub step: u64,
    pub reverse: TimelineReverse,
    pub tiers: Vec<TimelineTier>,
    pub max_entries: Option<u64>,
    pub max_bytes: Option<u64>,
    pub ring: Option<TimelineRing>,
    pub markers: Vec<TimelineMarker>,
    /// The page of retained ticks asked for.
    pub ticks: Vec<TimelineTick>,
    /// The index of the first tick of the page.
    pub start: u64,
}

impl DebugTimeline {
    /// The oldest tick the session can be taken back to, when it is known.
    pub fn oldest_tick(&self) -> Option<u64> {
        self.ring
            .as_ref()
            .and_then(|ring| ring.oldest)
            .or_else(|| self.ticks.first().map(|t| t.tick))
    }

    /// The newest retained tick, when it is known.
    pub fn newest_tick(&self) -> Option<u64> {
        self.ring
            .as_ref()
            .and_then(|ring| ring.newest)
            .or_else(|| self.ticks.last().map(|t| t.tick))
    }

    /// The markers at or after `tick`.
    pub fn markers_from(&self, tick: u64) -> impl Iterator<Item = &TimelineMarker> {
        self.markers.iter().filter(move |m| m.tick >= tick)
    }

    /// Whether a marker sits on `tick`.
    pub fn marker_at(&self, tick: u64) -> Option<&TimelineMarker> {
        self.markers.iter().find(|m| m.tick == tick)
    }

    /// One line for a status bar.
    pub fn summary(&self) -> String {
        let mut text = format!("tick {} step {}", self.tick, self.step);
        if let Some(ring) = &self.ring {
            text.push_str(&format!(", {} retained", ring.entries));
        }
        let reloads = self.markers.iter().filter(|m| m.is_reload()).count();
        let forks = self.markers.iter().filter(|m| m.is_divergence()).count();
        if reloads > 0 {
            text.push_str(&format!(", {reloads} reload(s)"));
        }
        if forks > 0 {
            text.push_str(&format!(", {forks} divergence(s)"));
        }
        if !self.reverse.available {
            if let Some(why) = &self.reverse.reason {
                text.push_str(&format!(", cannot go back: {why}"));
            }
        }
        text
    }
}

/// What `hidl/jumpToTick` agreed to: the tick it resolved the request to (the nearest retained at or
/// before it) and whether the host still has to perform it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugJump {
    pub tick: u64,
    pub pending: bool,
}

/// What `hidl/fixAndResume` answered when the change compiled and was swapped in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DebugFix {
    pub path: String,
    /// The host still has to restore its world and re-run the tick (the adapter queued the fix).
    pub pending: bool,
    pub migrated: Option<u64>,
    pub retained: Option<u64>,
}

fn unsigned(value: Option<&Value>) -> u64 {
    value.and_then(Value::as_u64).unwrap_or(0)
}

fn optional(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or("").to_owned()
}

/// Reads the body of a `hidl/timeline` answer.
pub fn parse_timeline(body: &Value) -> DebugTimeline {
    let reverse = body.get("reverse");
    let retention = body.get("retention");
    DebugTimeline {
        enabled: body.get("enabled").and_then(Value::as_bool) == Some(true),
        tick: unsigned(body.get("tick")),
        step: unsigned(body.get("step")),
        reverse: TimelineReverse {
            available: reverse
                .and_then(|r| r.get("available"))
                .and_then(Value::as_bool)
                == Some(true),
            across_ticks: reverse
                .and_then(|r| r.get("acrossTicks"))
                .and_then(Value::as_bool)
                == Some(true),
            reason: reverse
                .and_then(|r| r.get("reason"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        tiers: retention
            .and_then(|r| r.get("tiers"))
            .and_then(Value::as_array)
            .map(|tiers| {
                tiers
                    .iter()
                    .map(|tier| TimelineTier {
                        every: unsigned(tier.get("every")),
                        span: unsigned(tier.get("span")),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        max_entries: retention.and_then(|r| optional(r.get("maxEntries"))),
        max_bytes: retention.and_then(|r| optional(r.get("maxBytes"))),
        ring: body.get("ring").filter(|r| r.is_object()).map(|ring| TimelineRing {
            entries: unsigned(ring.get("entries")),
            oldest: optional(ring.get("oldest")),
            newest: optional(ring.get("newest")),
            pages: unsigned(ring.get("pages")),
            unique_pages: unsigned(ring.get("uniquePages")),
            shared_pages: unsigned(ring.get("sharedPages")),
            retained_bytes: unsigned(ring.get("retainedBytes")),
            copied_bytes: unsigned(ring.get("copiedBytes")),
            captures: unsigned(ring.get("captures")),
            evicted: unsigned(ring.get("evicted")),
            forks: unsigned(ring.get("forks")),
            gaps: unsigned(ring.get("gaps")),
            capture_micros: unsigned(ring.get("captureMicros")),
            last_capture_micros: unsigned(ring.get("lastCaptureMicros")),
        }),
        markers: body
            .get("markers")
            .and_then(Value::as_array)
            .map(|markers| {
                markers
                    .iter()
                    .map(|marker| TimelineMarker {
                        tick: unsigned(marker.get("tick")),
                        step: unsigned(marker.get("step")),
                        sequence: unsigned(marker.get("sequence")),
                        kind: text(marker.get("kind")),
                        detail: text(marker.get("detail")),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ticks: body
            .get("ticks")
            .and_then(Value::as_array)
            .map(|ticks| {
                ticks
                    .iter()
                    .map(|tick| TimelineTick {
                        tick: unsigned(tick.get("tick")),
                        effects: unsigned(tick.get("effects")),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        start: unsigned(body.get("start")),
    }
}

/// Reads the body of a `hidl/jumpToTick` answer.
pub fn parse_jump(body: &Value) -> Option<DebugJump> {
    Some(DebugJump {
        tick: body.get("tick").and_then(Value::as_u64)?,
        pending: body.get("pending").and_then(Value::as_bool) == Some(true),
    })
}

/// Reads the body of a `hidl/fixAndResume` answer.
pub fn parse_fix(body: &Value) -> DebugFix {
    DebugFix {
        path: text(body.get("path")),
        pending: body.get("pending").and_then(Value::as_bool) == Some(true),
        migrated: optional(body.get("migrated")),
        retained: optional(body.get("retained")),
    }
}

impl DebugClient {
    /// Whether the adapter says it can step and continue backwards (`supportsStepBack`).
    pub fn can_step_back(&self) -> bool {
        self.can("supportsStepBack")
    }

    /// Whether the adapter is the HIDL one, the one that has the `hidl/*` requests.
    pub fn is_hidl(&self) -> bool {
        self.adapter_kind == HIDL_KIND
    }

    /// Back to the previous line, over what ran since.
    pub fn step_back(&mut self) {
        if self.can_step_back() {
            self.go("stepBack");
        }
    }

    /// Back to the previous breakpoint, or to where the entry began.
    pub fn reverse_continue(&mut self) {
        if self.can_step_back() {
            self.go("reverseContinue");
        }
    }

    /// Asks the HIDL adapter where the session is in time. `start` and `count` page the retained ticks
    /// (at most [`MOST_TIMELINE_PAGE`]). The answer is [`DebugAnswer::Timeline`].
    pub fn timeline(&mut self, start: u32, count: u32) -> DebugRequestId {
        if self.state == DebugState::Ended || !self.is_hidl() {
            return self.answered_now(DebugAnswer::Failed(
                "The debugger doesn't record a timeline.".to_owned(),
            ));
        }
        let count = count.clamp(1, MOST_TIMELINE_PAGE);
        self.send(
            Kind::Timeline,
            "hidl/timeline",
            Some(json!({ "start": start, "count": count })),
        )
    }

    /// Asks the HIDL adapter to stop at the entry of a retained tick (the nearest one at or before
    /// `tick`). The answer is [`DebugAnswer::Custom`] of `hidl/jumpToTick`, read with [`parse_jump`];
    /// the stop itself comes as an event.
    pub fn jump_to_tick(&mut self, tick: u64) -> DebugRequestId {
        if self.state == DebugState::Ended || !self.is_hidl() {
            return self.answered_now(DebugAnswer::Failed(
                "The debugger can't go to a tick.".to_owned(),
            ));
        }
        self.send(
            Kind::Custom {
                command: "hidl/jumpToTick".to_owned(),
            },
            "hidl/jumpToTick",
            Some(json!({ "tick": tick })),
        )
    }

    /// Swaps an edited module into a session stopped on a fault and runs again from the start of the
    /// tick (or the entry). A change that does not compile is answered with its message
    /// ([`DebugAnswer::Failed`]) and the session stays at the fault with the old code. The answer is
    /// [`DebugAnswer::Custom`] of `hidl/fixAndResume`, read with [`parse_fix`].
    pub fn fix_and_resume(&mut self, path: &str, source: &str) -> DebugRequestId {
        if self.state == DebugState::Ended || !self.is_hidl() {
            return self.answered_now(DebugAnswer::Failed(
                "The debugger doesn't support Fix and Resume.".to_owned(),
            ));
        }
        self.send(
            Kind::Custom {
                command: "hidl/fixAndResume".to_owned(),
            },
            "hidl/fixAndResume",
            Some(json!({ "path": path, "source": source })),
        )
    }

    /// Replaces the result of the trapped call with what a read-only expression comes to
    /// (`hidl/patch`), and goes on. A budget fault cannot be patched.
    pub fn patch_fault(&mut self, expression: &str) -> DebugRequestId {
        if self.state != DebugState::Stopped || !self.is_hidl() {
            return self.answered_now(DebugAnswer::Failed(
                "The debugger isn't paused at an error.".to_owned(),
            ));
        }
        self.send(
            Kind::Custom {
                command: "hidl/patch".to_owned(),
            },
            "hidl/patch",
            Some(json!({ "expression": expression })),
        )
    }

    /// Ends the entry that trapped (`hidl/abandon`).
    pub fn abandon_entry(&mut self) -> DebugRequestId {
        if self.state != DebugState::Stopped || !self.is_hidl() {
            return self.answered_now(DebugAnswer::Failed(
                "The debugger isn't paused.".to_owned(),
            ));
        }
        self.send(
            Kind::Custom {
                command: "hidl/abandon".to_owned(),
            },
            "hidl/abandon",
            Some(json!({})),
        )
    }

    /// Any other request the adapter names itself. The answer is [`DebugAnswer::Custom`] with the
    /// command and the body (`null` when it had none). Only `hidl/` commands are accepted: DAP's own
    /// have their own methods.
    pub fn extension_request(&mut self, command: &str, arguments: Value) -> DebugRequestId {
        if self.state == DebugState::Ended || !command.starts_with("hidl/") {
            return self.answered_now(DebugAnswer::Failed(format!(
                "'{command}' isn't an extension request."
            )));
        }
        self.send(
            Kind::Custom {
                command: command.to_owned(),
            },
            command,
            Some(arguments),
        )
    }

    /// Starts another program in the session, such as the browser with the page of the server that is debugged. The adapter has to
    /// be one that opens a session for each process, as vscode-js-debug does. A configuration whose `request` is `attach` goes to
    /// one that runs already. What fails is written to the output.
    pub fn launch_beside(&mut self, configuration: Value) -> DebugRequestId {
        if self.state == DebugState::Ended {
            return self.answered_now(DebugAnswer::Failed("The debugger exited.".to_owned()));
        }
        let command = "startDebugging";
        let request = configuration["request"].as_str().unwrap_or("launch").to_owned();
        self.send(Kind::Custom { command: command.to_owned() }, command, Some(serde_json::json!({ "request": request, "configuration": configuration })))
    }

    // -- the answers ---------------------------------------------------------------------------

    pub(super) fn timeline_answered(
        &mut self,
        id: i64,
        kind: Kind,
        outcome: Result<Option<Value>, String>,
    ) {
        let answer = match (kind, outcome) {
            (Kind::Timeline, Ok(body)) => {
                DebugAnswer::Timeline(parse_timeline(&body.unwrap_or(Value::Null)))
            }
            (Kind::Custom { command }, Ok(body)) => DebugAnswer::Custom {
                command,
                body: body.unwrap_or(Value::Null),
            },
            (_, Err(message)) => DebugAnswer::Failed(message),
            _ => return,
        };
        self.reply(id, answer);
    }
}
