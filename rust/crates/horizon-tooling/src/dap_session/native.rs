//! What a debug session does with the native side of a program: data breakpoints, instruction breakpoints,
//! disassembly, memory, moving the instruction pointer (`goto`), running to a line, and the requests the adapter makes
//! of the client (`runInTerminal`, `startDebugging`). This is the Rust counterpart of
//! `DebugSession.{DataBreakpoints,InstructionBreakpoints,Disassembly,Memory,Goto,RunTo}.cs` and of the reverse
//! requests `DebugAdapterConnection.cs` answers as not done.
//!
//! Everything that is a question of the paused program (a data ID, an instruction, a block of memory, the targets of a
//! `goto`) is stamped with the session, the stop and the selected thread it came from, and is refused if the program
//! has gone on or another thread was picked since, as the C# does. The state machine sends nothing the host did not
//! ask for. The adapter's own requests are refused unless the host routed that command to itself
//! ([`DebugClient::route_reverse_requests`]), and then they wait for the host to answer them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use super::{
    DebugAnswer, DebugBreakpoint, DebugClient, DebugEvent, DebugEventKind, DebugRequestId,
    DebugState, Kind,
};
use crate::dap::DapMessage;
use crate::json_numbers::json_i32;

/// The most data breakpoints or instruction breakpoints a session keeps.
pub const MOST_NATIVE_BREAKPOINTS: usize = 1_024;
/// The most memory one request reads.
pub const MOST_MEMORY_BYTES: i32 = 4_096;
/// The most instructions one request disassembles.
pub const MOST_INSTRUCTIONS: i32 = 256;
/// The most requests of the adapter's that wait for the host.
pub const MOST_REVERSE_REQUESTS: usize = 64;
/// The most arguments of a program the adapter asks to have run in a terminal.
pub const MOST_TERMINAL_ARGUMENTS: usize = 1_024;
/// The most bytes of one of them, and of a variable's name or value.
pub const MOST_TERMINAL_ARGUMENT_BYTES: usize = 32 * 1_024;
/// The most variables the adapter can ask to be set for a program run in a terminal.
pub const MOST_TERMINAL_VARIABLES: usize = 1_024;

/// The adapter commands that can be routed to the host.
pub const REVERSE_COMMANDS: &[&str] = &["runInTerminal", "startDebugging"];

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

/// A data ID obtained from one paused frame. Only the session it came from can install it, and only while the
/// program is stopped where it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugDataBreakpointInfo {
    owner: u64,
    epoch: u64,
    selection: u64,
    pub data_id: Option<String>,
    pub description: String,
    pub access_types: Vec<String>,
}

/// A breakpoint on a piece of data, read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugDataBreakpoint {
    pub data_id: String,
    pub description: String,
    /// `read`, `write` or `readWrite`.
    pub access_type: String,
    pub enabled: bool,
    pub id: i32,
    pub verified: bool,
    pub message: Option<String>,
}

/// A breakpoint on a machine instruction, by its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugInstructionBreakpoint {
    pub address: String,
    pub description: String,
    pub enabled: bool,
    pub id: i32,
    pub verified: bool,
    pub message: Option<String>,
}

/// One machine instruction of a disassembly, the address and text as the adapter gave them. It can be made a
/// breakpoint while the program is still stopped where it was disassembled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugInstruction {
    pub address: String,
    pub instruction: String,
    pub bytes: String,
    pub symbol: Option<String>,
    owner: u64,
    epoch: u64,
    selection: u64,
    offered: String,
}

/// A block of the program's memory. What could not be read follows the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugMemory {
    pub address: String,
    pub data: Vec<u8>,
    pub unreadable_bytes: i64,
}

/// A place execution can be moved to, on the line that was asked about. Lines and columns count from 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugGotoTarget {
    pub id: i32,
    pub label: String,
    pub line: u32,
    pub column: u32,
}

/// The targets of a `goto` on one line, belonging to one paused thread and one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugGotoTargets {
    owner: u64,
    epoch: u64,
    selection: u64,
    request: u64,
    pub thread: i32,
    pub targets: Vec<DebugGotoTarget>,
}

/// A request the adapter made of the client that the host routed to itself.
#[derive(Debug, Clone, PartialEq)]
pub struct DebugReverseRequest {
    /// The adapter's number for it, which [`DebugClient::answer_reverse_request`] answers by.
    pub seq: i64,
    pub command: String,
    pub arguments: Value,
}

/// A program the adapter asks to have run in a terminal of the host's, read and checked from a `runInTerminal`
/// request. Nothing has been run: starting it is the host's decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunInTerminal {
    /// `integrated` or `external`.
    pub kind: String,
    pub title: Option<String>,
    /// Empty when the adapter leaves it to the host.
    pub working_directory: String,
    pub arguments: Vec<String>,
    /// The variables to set, a `None` to remove one.
    pub environment: Vec<(String, Option<String>)>,
    /// Whether the arguments may be read by a shell (they are one command line) rather than being exact.
    pub shell_interpreted: bool,
}

/// What the host did about a `runInTerminal` request, the ids of what it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunInTerminalOutcome {
    pub process_id: Option<u32>,
    pub shell_process_id: Option<u32>,
}

impl DebugReverseRequest {
    /// The `runInTerminal` this is, or why it isn't one that can be done.
    pub fn run_in_terminal(&self) -> Result<RunInTerminal, String> {
        if self.command != "runInTerminal" {
            return Err("Not a runInTerminal request.".to_owned());
        }
        let text = |key: &str| self.arguments.get(key).and_then(Value::as_str);
        let working_directory = text("cwd").unwrap_or_default().to_owned();
        if working_directory.contains('\0') {
            return Err("The working directory isn't a path.".to_owned());
        }
        let arguments = self
            .arguments
            .get("args")
            .and_then(Value::as_array)
            .ok_or("The request has no arguments.")?;
        if arguments.is_empty() || arguments.len() > MOST_TERMINAL_ARGUMENTS {
            return Err("The request has no program or too many arguments.".to_owned());
        }
        let arguments: Vec<String> = arguments
            .iter()
            .map(|argument| {
                argument
                    .as_str()
                    .filter(|a| a.len() <= MOST_TERMINAL_ARGUMENT_BYTES && !a.contains('\0'))
                    .map(str::to_owned)
                    .ok_or("An argument isn't text or is too long.")
            })
            .collect::<Result<_, _>>()?;
        if arguments[0].is_empty() {
            return Err("The request has no program.".to_owned());
        }
        let mut environment = Vec::new();
        if let Some(object) = self.arguments.get("env").and_then(Value::as_object) {
            if object.len() > MOST_TERMINAL_VARIABLES {
                return Err("The request sets too many environment variables.".to_owned());
            }
            for (name, value) in object {
                if name.is_empty()
                    || name.contains(['=', '\0'])
                    || name.len() > MOST_TERMINAL_ARGUMENT_BYTES
                {
                    return Err(format!("'{name}' isn't a valid environment variable name."));
                }
                let value = match value {
                    Value::Null => None,
                    Value::String(text)
                        if text.len() <= MOST_TERMINAL_ARGUMENT_BYTES && !text.contains('\0') =>
                    {
                        Some(text.clone())
                    }
                    _ => return Err(format!("The value of '{name}' isn't text.")),
                };
                environment.push((name.clone(), value));
            }
        }
        let kind = match text("kind") {
            Some("external") => "external",
            _ => "integrated",
        };
        Ok(RunInTerminal {
            kind: kind.to_owned(),
            title: text("title").map(str::to_owned),
            working_directory,
            arguments,
            environment,
            shell_interpreted: self
                .arguments
                .get("argsCanBeInterpretedByShell")
                .and_then(Value::as_bool)
                == Some(true),
        })
    }
}

/// Whether two instruction addresses are the same one, compared as numbers when they are (`0x10` and `0X0010`) and as
/// text when they are not.
#[must_use]
pub fn same_instruction_address(one: &str, two: &str) -> bool {
    fn number(value: &str) -> Option<u64> {
        let digits = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
            .unwrap_or(value);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u64::from_str_radix(digits, 16).ok()
    }
    match (number(one), number(two)) {
        (Some(first), Some(second)) => first == second,
        _ => one.eq_ignore_ascii_case(two),
    }
}

// -- the two families of breakpoints that are placed the same way ----------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    Data,
    Instruction,
}

impl Family {
    fn command(self) -> &'static str {
        match self {
            Self::Data => "setDataBreakpoints",
            Self::Instruction => "setInstructionBreakpoints",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Data => "supportsDataBreakpoints",
            Self::Instruction => "supportsInstructionBreakpoints",
        }
    }

    fn same(self, one: &str, two: &str) -> bool {
        match self {
            Self::Data => one == two,
            Self::Instruction => same_instruction_address(one, two),
        }
    }

    pub(super) fn done(self, ok: bool) -> DebugAnswer {
        match self {
            Self::Data => DebugAnswer::DataBreakpointsSet(ok),
            Self::Instruction => DebugAnswer::InstructionBreakpointsSet(ok),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Row {
    key: String,
    description: String,
    access: String,
    enabled: bool,
    id: i32,
    verified: bool,
    message: Option<String>,
}

impl Row {
    fn new(key: &str, description: &str, access: &str) -> Self {
        Self {
            key: key.to_owned(),
            description: description.to_owned(),
            access: access.to_owned(),
            enabled: true,
            id: -1,
            verified: false,
            message: None,
        }
    }

    fn wire(&self, family: Family) -> Value {
        match family {
            Family::Data => json!({ "dataId": self.key, "accessType": self.access }),
            Family::Instruction => json!({ "instructionReference": self.key }),
        }
    }
}

#[derive(Debug, Clone)]
enum Op {
    Add(Row),
    Enable(String, bool),
    Remove(String),
    EnableAll(bool),
    Clear,
}

fn apply(family: Family, rows: &[Row], op: &Op) -> Vec<Row> {
    match op {
        Op::Add(row) => {
            let mut rows = rows.to_vec();
            if rows.len() < MOST_NATIVE_BREAKPOINTS
                && !rows.iter().any(|r| family.same(&r.key, &row.key))
            {
                rows.push(row.clone());
            }
            rows
        }
        Op::Enable(key, enabled) => rows
            .iter()
            .cloned()
            .map(|mut row| {
                if family.same(&row.key, key) {
                    row.enabled = *enabled;
                }
                row
            })
            .collect(),
        Op::Remove(key) => rows
            .iter()
            .filter(|row| !family.same(&row.key, key))
            .cloned()
            .collect(),
        Op::EnableAll(enabled) => rows
            .iter()
            .cloned()
            .map(|mut row| {
                row.enabled = *enabled;
                row
            })
            .collect(),
        Op::Clear => Vec::new(),
    }
}

// What the adapter put where, in the order the enabled ones were asked for
fn placed(wanted: Vec<Row>, body: Option<&Value>) -> Vec<Row> {
    let said = body
        .and_then(|b| b.get("breakpoints"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut index = 0;
    wanted
        .into_iter()
        .map(|mut row| {
            let result = if row.enabled && index < said.len() {
                index += 1;
                Some(&said[index - 1])
            } else {
                None
            };
            row.id = json_i32(result.and_then(|r| r.get("id")), -1);
            row.verified = result
                .and_then(|r| r.get("verified"))
                .and_then(Value::as_bool)
                == Some(true);
            row.message = result
                .and_then(|r| r.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            row
        })
        .collect()
}

#[derive(Debug)]
struct Queued {
    host: i64,
    op: Op,
    /// The stop and the thread what is being added came from, which it must still be at.
    adding: Option<(u64, u64)>,
}

#[derive(Debug)]
struct RunTarget {
    file: String,
    line: u32,
    original: Vec<DebugBreakpoint>,
    host: i64,
    /// Whether the breakpoint at the line is still being placed, before the program goes on.
    placing: bool,
}

#[derive(Debug)]
pub(super) struct Native {
    owner: u64,
    data: Vec<Row>,
    instructions: Vec<Row>,
    data_queue: VecDeque<Queued>,
    instruction_queue: VecDeque<Queued>,
    data_busy: bool,
    instruction_busy: bool,
    goto_request: u64,
    run: Option<RunTarget>,
    reverse: VecDeque<DebugReverseRequest>,
    reverse_open: Vec<(i64, String)>,
    routed: Vec<String>,
}

impl Native {
    pub(super) fn new() -> Self {
        Self {
            owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
            data: Vec::new(),
            instructions: Vec::new(),
            data_queue: VecDeque::new(),
            instruction_queue: VecDeque::new(),
            data_busy: false,
            instruction_busy: false,
            goto_request: 0,
            run: None,
            reverse: VecDeque::new(),
            reverse_open: Vec::new(),
            routed: Vec::new(),
        }
    }

    /// Whether the host asked for the adapter's request to be routed to it.
    pub(super) fn routes(&self, command: &str) -> bool {
        self.routed.iter().any(|routed| routed == command)
    }

    fn rows(&self, family: Family) -> &Vec<Row> {
        match family {
            Family::Data => &self.data,
            Family::Instruction => &self.instructions,
        }
    }

    fn rows_mut(&mut self, family: Family) -> &mut Vec<Row> {
        match family {
            Family::Data => &mut self.data,
            Family::Instruction => &mut self.instructions,
        }
    }

    fn queue_mut(&mut self, family: Family) -> &mut VecDeque<Queued> {
        match family {
            Family::Data => &mut self.data_queue,
            Family::Instruction => &mut self.instruction_queue,
        }
    }

    fn busy(&self, family: Family) -> bool {
        match family {
            Family::Data => self.data_busy,
            Family::Instruction => self.instruction_busy,
        }
    }

    fn set_busy(&mut self, family: Family, busy: bool) {
        match family {
            Family::Data => self.data_busy = busy,
            Family::Instruction => self.instruction_busy = busy,
        }
    }
}

fn verified_of(point: &Value) -> bool {
    point.get("verified").and_then(Value::as_bool) == Some(true)
}

fn message_of(point: &Value) -> Option<String> {
    point
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn stamp_text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

impl DebugClient {
    /// Whether the adapter can break on data.
    #[must_use]
    pub fn can_set_data_breakpoints(&self) -> bool {
        self.can("supportsDataBreakpoints")
    }

    #[must_use]
    pub fn can_set_instruction_breakpoints(&self) -> bool {
        self.can("supportsInstructionBreakpoints")
    }

    #[must_use]
    pub fn can_disassemble(&self) -> bool {
        self.can("supportsDisassembleRequest")
    }

    /// Whether the adapter steps by instruction.
    #[must_use]
    pub fn can_step_instruction(&self) -> bool {
        self.can("supportsSteppingGranularity")
    }

    #[must_use]
    pub fn can_read_memory(&self) -> bool {
        self.can("supportsReadMemoryRequest")
    }

    #[must_use]
    pub fn can_goto(&self) -> bool {
        self.can("supportsGotoTargetsRequest")
    }

    /// The data breakpoints, as the adapter placed them.
    #[must_use]
    pub fn data_breakpoints(&self) -> Vec<DebugDataBreakpoint> {
        self.native
            .data
            .iter()
            .map(|row| DebugDataBreakpoint {
                data_id: row.key.clone(),
                description: row.description.clone(),
                access_type: row.access.clone(),
                enabled: row.enabled,
                id: row.id,
                verified: row.verified,
                message: row.message.clone(),
            })
            .collect()
    }

    /// The instruction breakpoints, as the adapter placed them.
    #[must_use]
    pub fn instruction_breakpoints(&self) -> Vec<DebugInstructionBreakpoint> {
        self.native
            .instructions
            .iter()
            .map(|row| DebugInstructionBreakpoint {
                address: row.key.clone(),
                description: row.description.clone(),
                enabled: row.enabled,
                id: row.id,
                verified: row.verified,
                message: row.message.clone(),
            })
            .collect()
    }

    // -- data breakpoints ------------------------------------------------------------------------

    /// Asks whether a variable (by the reference of what holds it and its name) can be broken on, while stopped.
    /// The answer is [`DebugAnswer::DataBreakpointInfo`], `None` when it can't be asked or the program has moved on.
    pub fn data_breakpoint_info(
        &mut self,
        reference: i32,
        name: &str,
        frame_id: i32,
    ) -> DebugRequestId {
        if !self.can_set_data_breakpoints() || self.state != DebugState::Stopped || reference <= 0 {
            return self.answered_now(DebugAnswer::DataBreakpointInfo(None));
        }
        let (epoch, selection) = (self.epoch, self.selection);
        self.send(
            Kind::DataInfo {
                epoch,
                selection,
                name: name.to_owned(),
            },
            "dataBreakpointInfo",
            Some(json!({ "variablesReference": reference, "name": name, "frameId": frame_id })),
        )
    }

    /// Adds a data breakpoint offered by [`data_breakpoint_info`](Self::data_breakpoint_info), for read, write or
    /// `readWrite` access as the adapter offered. The answer is [`DebugAnswer::DataBreakpointsSet`].
    pub fn add_data_breakpoint(
        &mut self,
        info: &DebugDataBreakpointInfo,
        access_type: &str,
    ) -> DebugRequestId {
        let Some(data_id) = info.data_id.as_deref().filter(|id| !id.is_empty()) else {
            return self.answered_now(DebugAnswer::DataBreakpointsSet(false));
        };
        if !info.access_types.iter().any(|a| a == access_type) || info.owner != self.native.owner {
            return self.answered_now(DebugAnswer::DataBreakpointsSet(false));
        }
        let row = Row::new(data_id, &info.description, access_type);
        self.change_rows(
            Family::Data,
            Op::Add(row),
            Some((info.epoch, info.selection)),
        )
    }

    pub fn enable_data_breakpoint(&mut self, data_id: &str, enabled: bool) -> DebugRequestId {
        self.change_rows(Family::Data, Op::Enable(data_id.to_owned(), enabled), None)
    }

    pub fn remove_data_breakpoint(&mut self, data_id: &str) -> DebugRequestId {
        self.change_rows(Family::Data, Op::Remove(data_id.to_owned()), None)
    }

    pub fn enable_data_breakpoints(&mut self, enabled: bool) -> DebugRequestId {
        self.change_rows(Family::Data, Op::EnableAll(enabled), None)
    }

    pub fn clear_data_breakpoints(&mut self) -> DebugRequestId {
        self.change_rows(Family::Data, Op::Clear, None)
    }

    // -- instruction breakpoints -------------------------------------------------------------------

    /// Adds a breakpoint on an instruction a disassembly gave while the program is still where it was disassembled.
    /// The answer is [`DebugAnswer::InstructionBreakpointsSet`].
    pub fn add_instruction_breakpoint(&mut self, instruction: &DebugInstruction) -> DebugRequestId {
        if instruction.owner != self.native.owner
            || instruction.address.is_empty()
            || instruction.offered != instruction.address
        {
            return self.answered_now(DebugAnswer::InstructionBreakpointsSet(false));
        }
        let row = Row::new(&instruction.address, &instruction.instruction, "");
        self.change_rows(
            Family::Instruction,
            Op::Add(row),
            Some((instruction.epoch, instruction.selection)),
        )
    }

    pub fn enable_instruction_breakpoint(
        &mut self,
        address: &str,
        enabled: bool,
    ) -> DebugRequestId {
        self.change_rows(
            Family::Instruction,
            Op::Enable(address.to_owned(), enabled),
            None,
        )
    }

    pub fn remove_instruction_breakpoint(&mut self, address: &str) -> DebugRequestId {
        self.change_rows(Family::Instruction, Op::Remove(address.to_owned()), None)
    }

    pub fn enable_instruction_breakpoints(&mut self, enabled: bool) -> DebugRequestId {
        self.change_rows(Family::Instruction, Op::EnableAll(enabled), None)
    }

    pub fn clear_instruction_breakpoints(&mut self) -> DebugRequestId {
        self.change_rows(Family::Instruction, Op::Clear, None)
    }

    // Breakpoints of a family are placed one request at a time, each change working from what the one before it left
    fn change_rows(
        &mut self,
        family: Family,
        op: Op,
        adding: Option<(u64, u64)>,
    ) -> DebugRequestId {
        if !self.can(family.capability()) || self.state != DebugState::Stopped {
            return self.answered_now(family.done(false));
        }
        if adding
            .is_some_and(|(epoch, selection)| epoch != self.epoch || selection != self.selection)
        {
            return self.answered_now(family.done(false));
        }
        self.next_seq += 1;
        let host = self.next_seq;
        self.native
            .queue_mut(family)
            .push_back(Queued { host, op, adding });
        self.pump_rows(family);
        host
    }

    fn pump_rows(&mut self, family: Family) {
        while !self.native.busy(family) {
            let Some(queued) = self.native.queue_mut(family).pop_front() else {
                return;
            };
            let current = self.state == DebugState::Stopped
                && queued.adding.is_none_or(|(epoch, selection)| {
                    epoch == self.epoch && selection == self.selection
                });
            if !current {
                self.reply(queued.host, family.done(false));
                continue;
            }
            let wanted = apply(family, self.native.rows(family), &queued.op);
            let list: Vec<Value> = wanted
                .iter()
                .filter(|row| row.enabled)
                .map(|row| row.wire(family))
                .collect();
            self.native.set_busy(family, true);
            self.send(
                Kind::SetRows {
                    host: queued.host,
                    family,
                    wanted,
                },
                family.command(),
                Some(json!({ "breakpoints": list })),
            );
        }
    }

    // Whether a stop is at a breakpoint of the adapter's own (data or instruction), which has no condition or count to judge
    pub(super) fn native_hit(&self, body: Option<&Value>) -> bool {
        let Some(ids) = body
            .and_then(|b| b.get("hitBreakpointIds"))
            .and_then(Value::as_array)
        else {
            return false;
        };
        ids.iter().any(|id| {
            let id = json_i32(Some(id), -1);
            id >= 0
                && [Family::Data, Family::Instruction].iter().any(|family| {
                    self.native
                        .rows(*family)
                        .iter()
                        .any(|row| row.enabled && row.id == id)
                })
        })
    }

    // A breakpoint of the adapter's own verified, rejected or moved
    pub(super) fn native_moved(&mut self, point: Option<&Value>) {
        let Some(point) = point else { return };
        let id = json_i32(point.get("id"), -1);
        if id < 0 {
            return;
        }
        let mut changed = false;
        for family in [Family::Data, Family::Instruction] {
            if let Some(row) = self.native.rows_mut(family).iter_mut().find(|r| r.id == id) {
                row.verified = verified_of(point);
                row.message = message_of(point);
                changed = true;
            }
        }
        if changed {
            self.event(DebugEvent::new(DebugEventKind::BreakpointsChanged, ""));
        }
    }

    // -- disassembly, memory and going --------------------------------------------------------------

    /// The instructions beginning at a memory reference (a paused frame's instruction pointer reference), at most
    /// [`MOST_INSTRUCTIONS`]. The answer is [`DebugAnswer::Disassembly`], `None` when it can't be asked or the
    /// program has moved on.
    pub fn disassemble(&mut self, reference: &str, count: i32) -> DebugRequestId {
        if !self.can_disassemble()
            || self.state != DebugState::Stopped
            || reference.trim().is_empty()
            || !(1..=MOST_INSTRUCTIONS).contains(&count)
        {
            return self.answered_now(DebugAnswer::Disassembly(None));
        }
        let (epoch, selection) = (self.epoch, self.selection);
        self.send(
            Kind::Disassemble { epoch, selection },
            "disassemble",
            Some(json!({ "memoryReference": reference, "instructionCount": count, "resolveSymbols": true })),
        )
    }

    /// The next instruction, over calls.
    pub fn step_instruction_over(&mut self) {
        if self.can_step_instruction() {
            self.go_with("next", Some("instruction"), false);
        }
    }

    /// The next instruction, into a call.
    pub fn step_instruction_in(&mut self) {
        if self.can_step_instruction() {
            self.go_with("stepIn", Some("instruction"), false);
        }
    }

    /// Reads memory from a reference, at most [`MOST_MEMORY_BYTES`] of it. The answer is [`DebugAnswer::Memory`],
    /// `None` when it can't be asked or the program has moved on, [`DebugAnswer::Failed`] for what isn't a block.
    pub fn read_memory(&mut self, reference: &str, offset: i64, count: i32) -> DebugRequestId {
        if !self.can_read_memory()
            || self.state != DebugState::Stopped
            || reference.trim().is_empty()
            || !(1..=MOST_MEMORY_BYTES).contains(&count)
            || !(-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&offset)
        {
            return self.answered_now(DebugAnswer::Memory(None));
        }
        let (epoch, selection) = (self.epoch, self.selection);
        self.send(
            Kind::Memory {
                epoch,
                selection,
                count,
            },
            "readMemory",
            Some(json!({ "memoryReference": reference, "offset": offset, "count": count })),
        )
    }

    /// Asks the adapter for the places on a line (counted from 0) execution can be moved to, which changes nothing.
    /// The answer is [`DebugAnswer::GotoTargets`], `None` when the program has moved on since.
    pub fn prepare_goto(&mut self, file: &str, line: u32) -> DebugRequestId {
        if !self.can_goto() || self.state != DebugState::Stopped || self.stopped_thread < 0 {
            return self.answered_now(DebugAnswer::GotoTargets(None));
        }
        self.native.goto_request += 1;
        let (epoch, selection, request, thread) = (
            self.epoch,
            self.selection,
            self.native.goto_request,
            self.stopped_thread,
        );
        self.send(
            Kind::GotoTargets {
                epoch,
                selection,
                request,
                thread,
                line,
            },
            "gotoTargets",
            Some(json!({ "source": { "path": file }, "line": line + 1 })),
        )
    }

    fn goto_current(&self, found: &DebugGotoTargets) -> bool {
        found.owner == self.native.owner
            && self.can_goto()
            && self.state == DebugState::Stopped
            && found.thread == self.stopped_thread
            && found.epoch == self.epoch
            && found.selection == self.selection
            && found.request == self.native.goto_request
    }

    /// Moves the instruction pointer to one of the targets offered. What is skipped is not run. The adapter's
    /// `stopped` event then gives the new stack. The answer is [`DebugAnswer::Moved`].
    pub fn goto_target(&mut self, found: &DebugGotoTargets, target: i32) -> DebugRequestId {
        if !self.goto_current(found) || !found.targets.iter().any(|t| t.id == target) {
            return self.answered_now(DebugAnswer::Moved(false));
        }
        self.native.goto_request += 1;
        self.epoch += 1;
        self.send(
            Kind::Goto,
            "goto",
            Some(json!({ "threadId": found.thread, "targetId": target })),
        )
    }

    // -- running to a line ---------------------------------------------------------------------------

    /// Runs to a line (counted from 0) of a file: a breakpoint is placed there for this one run, the program goes on,
    /// and when it stops, wherever and why, the file's own breakpoints are put back. The answer is
    /// [`DebugAnswer::RunToStarted`] when the program went on, `false` when it could not be started (it isn't stopped,
    /// or another run is being set up), [`DebugAnswer::Failed`] when the debugger could not place a breakpoint there.
    pub fn run_to(&mut self, file: &str, line: u32) -> DebugRequestId {
        if self.state != DebugState::Stopped || self.native.run.is_some() {
            return self.answered_now(DebugAnswer::RunToStarted(false));
        }
        let original: Vec<DebugBreakpoint> = self
            .breakpoints
            .get(&file.to_lowercase())
            .map(|set| set.placed.iter().map(|one| one.wanted.clone()).collect())
            .unwrap_or_default();
        self.next_seq += 1;
        let host = self.next_seq;
        self.native.run = Some(RunTarget {
            file: file.to_owned(),
            line,
            original: original.clone(),
            host,
            placing: true,
        });
        self.send_breakpoints(file, original);
        host
    }

    // The breakpoints of a file as the run to a line wants them: the line added, what was asked for kept to put back
    pub(super) fn with_run_target(
        &mut self,
        file: &str,
        set: Vec<DebugBreakpoint>,
    ) -> Vec<DebugBreakpoint> {
        let Some(target) = self
            .native
            .run
            .as_mut()
            .filter(|target| target.file.eq_ignore_ascii_case(file))
        else {
            return set;
        };
        target.original = set.clone();
        let line = target.line;
        let mut merged: Vec<DebugBreakpoint> = set.into_iter().filter(|b| b.line != line).collect();
        merged.push(DebugBreakpoint::at(line));
        merged
    }

    // A setBreakpoints of a file was answered (or refused): the run to a line goes on once its own is in
    pub(super) fn run_to_answered(&mut self, key: &str, generation: u64, failed: Option<String>) {
        let Some(target) = self.native.run.as_ref().filter(|t| t.placing) else {
            return;
        };
        if target.file.to_lowercase() != key {
            return;
        }
        // A newer set of the file is on its way, and has the line too
        let Some(set) = self
            .breakpoints
            .get(key)
            .filter(|set| set.generation == generation)
        else {
            return;
        };
        if let Some(message) = failed {
            self.run_to_failed(&message);
            return;
        }
        let line = target.line;
        if !set
            .placed
            .iter()
            .any(|p| p.wanted.line == line && p.verified)
        {
            self.run_to_failed("The debugger can't set a breakpoint at the cursor.");
            return;
        }
        let host = target.host;
        if let Some(target) = self.native.run.as_mut() {
            target.placing = false;
        }
        self.reply(host, DebugAnswer::RunToStarted(true));
        self.go_with("continue", None, true);
    }

    fn run_to_failed(&mut self, message: &str) {
        if let Some(target) = self.native.run.take() {
            self.reply(target.host, DebugAnswer::Failed(message.to_owned()));
            if self.state != DebugState::Ended {
                self.send_breakpoints(&target.file, target.original);
            }
        }
    }

    // Whatever stopped the program, the breakpoints of the file are as they were asked for again
    pub(super) fn clear_run_target(&mut self) {
        if let Some(target) = self.native.run.take() {
            if self.state != DebugState::Ended {
                self.send_breakpoints(&target.file, target.original);
            }
        }
    }

    /// Whether a run to a line is being set up, which keeps the other ways of going on from starting.
    #[must_use]
    pub fn preparing_run_to(&self) -> bool {
        self.native.run.as_ref().is_some_and(|run| run.placing)
    }

    // -- what the adapter asks of this side --------------------------------------------------------------

    /// Says which of the adapter's own requests ([`REVERSE_COMMANDS`]) the host takes on, the rest are refused as
    /// they always were. A routed request waits for [`take_reverse_requests`](Self::take_reverse_requests) and is
    /// answered with [`answer_reverse_request`](Self::answer_reverse_request). Nothing is done for the adapter
    /// without this: it is told the client can't, and routing `runInTerminal` is what tells it the client can.
    /// Call it before `launch` or `attach`.
    pub fn route_reverse_requests<'a>(&mut self, commands: impl IntoIterator<Item = &'a str>) {
        self.native.routed = commands
            .into_iter()
            .filter(|c| REVERSE_COMMANDS.contains(c))
            .map(str::to_owned)
            .collect();
        self.native.routed.sort();
        self.native.routed.dedup();
    }

    /// Whether the host takes a request of the adapter's.
    #[must_use]
    pub fn routes_reverse_request(&self, command: &str) -> bool {
        self.native.routes(command)
    }

    /// The adapter's requests the host routed to itself, oldest first.
    pub fn take_reverse_requests(&mut self) -> Vec<DebugReverseRequest> {
        self.native.reverse.drain(..).collect()
    }

    /// The oldest of the adapter's requests the host routed to itself, `None` when none waits.
    pub fn take_reverse_request(&mut self) -> Option<DebugReverseRequest> {
        self.native.reverse.pop_front()
    }

    /// Answers a routed request of the adapter's, the body when it went and the message when it didn't. False for a
    /// request that is not waiting (answered already, or the session ended).
    pub fn answer_reverse_request(&mut self, seq: i64, outcome: Result<Value, String>) -> bool {
        let Some(at) = self
            .native
            .reverse_open
            .iter()
            .position(|(open, _)| *open == seq)
        else {
            return false;
        };
        let (_, command) = self.native.reverse_open.remove(at);
        self.native.reverse.retain(|request| request.seq != seq);
        let (success, body, message) = match outcome {
            Ok(body) => (true, Some(body), None),
            Err(message) => (false, None, Some(message)),
        };
        self.next_seq += 1;
        let own = self.next_seq;
        self.outbox.push_back(DapMessage::response(
            own, seq, command, success, body, message,
        ));
        true
    }

    /// Answers a `runInTerminal` request with what the host started, or why it didn't.
    pub fn answer_run_in_terminal(
        &mut self,
        seq: i64,
        outcome: Result<RunInTerminalOutcome, String>,
    ) -> bool {
        self.answer_reverse_request(
            seq,
            outcome.map(|started| {
                let mut body = json!({});
                if let Some(id) = started.process_id {
                    body["processId"] = json!(id);
                }
                if let Some(id) = started.shell_process_id {
                    body["shellProcessId"] = json!(id);
                }
                body
            }),
        )
    }

    // A request of the adapter's came in
    pub(super) fn reverse_arrived(&mut self, message: DapMessage) {
        let command = message.command.unwrap_or_default();
        let routed = self.native.routes(&command) && self.state != DebugState::Ended;
        if routed && self.native.reverse_open.len() < MOST_REVERSE_REQUESTS {
            self.native
                .reverse_open
                .push((message.seq, command.clone()));
            self.native.reverse.push_back(DebugReverseRequest {
                seq: message.seq,
                command,
                arguments: message.arguments.unwrap_or(Value::Null),
            });
            return;
        }
        let why = if routed {
            "too many pending requests"
        } else {
            "not supported"
        };
        self.next_seq += 1;
        let own = self.next_seq;
        self.outbox.push_back(DapMessage::response(
            own,
            message.seq,
            command,
            false,
            None,
            Some(why.to_owned()),
        ));
    }

    // -- the answers ---------------------------------------------------------------------------------------

    pub(super) fn native_answered(
        &mut self,
        id: i64,
        kind: Kind,
        outcome: Result<Option<Value>, String>,
    ) {
        match kind {
            Kind::DataInfo {
                epoch,
                selection,
                name,
            } => {
                let answer = match outcome {
                    Ok(body) => {
                        let body = body.unwrap_or(Value::Null);
                        let access: Vec<String> =
                            match body.get("accessTypes").and_then(Value::as_array) {
                                Some(list) => {
                                    let mut kinds: Vec<String> = Vec::new();
                                    for item in list.iter().filter_map(Value::as_str) {
                                        if matches!(item, "read" | "write" | "readWrite")
                                            && !kinds.iter().any(|k| k == item)
                                        {
                                            kinds.push(item.to_owned());
                                        }
                                    }
                                    kinds
                                }
                                None => vec!["write".to_owned()],
                            };
                        let info = DebugDataBreakpointInfo {
                            owner: self.native.owner,
                            epoch,
                            selection,
                            data_id: stamp_text(body.get("dataId")),
                            description: stamp_text(body.get("description")).unwrap_or(name),
                            access_types: access,
                        };
                        let current = self.state == DebugState::Stopped
                            && epoch == self.epoch
                            && selection == self.selection;
                        DebugAnswer::DataBreakpointInfo(current.then_some(info))
                    }
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::SetRows {
                host,
                family,
                wanted,
            } => {
                self.native.set_busy(family, false);
                match outcome {
                    Ok(body) if self.state != DebugState::Ended => {
                        *self.native.rows_mut(family) = placed(wanted, body.as_ref());
                        self.event(DebugEvent::new(DebugEventKind::BreakpointsChanged, ""));
                        self.reply(host, family.done(true));
                    }
                    Ok(_) => {
                        self.reply(host, family.done(false));
                    }
                    Err(message) => {
                        self.reply(host, DebugAnswer::Failed(message));
                    }
                }
                self.pump_rows(family);
            }
            Kind::Disassemble { epoch, selection } => {
                let answer = match outcome {
                    Ok(body) => {
                        if self.state != DebugState::Stopped
                            || epoch != self.epoch
                            || selection != self.selection
                        {
                            DebugAnswer::Disassembly(None)
                        } else {
                            let owner = self.native.owner;
                            let list = body
                                .as_ref()
                                .and_then(|b| b.get("instructions"))
                                .and_then(Value::as_array)
                                .map(|list| {
                                    list.iter()
                                        .filter(|item| item.is_object())
                                        .filter_map(|item| {
                                            let address = stamp_text(item.get("address"))?;
                                            let instruction = stamp_text(item.get("instruction"))?;
                                            (!address.is_empty() && !instruction.is_empty()).then(
                                                || DebugInstruction {
                                                    offered: address.clone(),
                                                    address,
                                                    instruction,
                                                    bytes: stamp_text(item.get("instructionBytes"))
                                                        .unwrap_or_default(),
                                                    symbol: stamp_text(item.get("symbol")),
                                                    owner,
                                                    epoch,
                                                    selection,
                                                },
                                            )
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            DebugAnswer::Disassembly(Some(list))
                        }
                    }
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Memory {
                epoch,
                selection,
                count,
            } => {
                let answer = match outcome {
                    Ok(body) => {
                        if self.state != DebugState::Stopped
                            || epoch != self.epoch
                            || selection != self.selection
                        {
                            DebugAnswer::Memory(None)
                        } else {
                            match body {
                                None => DebugAnswer::Memory(None),
                                Some(body) => memory_of(&body, count),
                            }
                        }
                    }
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::GotoTargets {
                epoch,
                selection,
                request,
                thread,
                line,
            } => {
                let answer = match outcome {
                    Ok(body) => {
                        let targets: Vec<DebugGotoTarget> = body
                            .as_ref()
                            .and_then(|b| b.get("targets"))
                            .and_then(Value::as_array)
                            .map(|list| {
                                list.iter()
                                    .filter(|item| item.is_object())
                                    .filter_map(|item| {
                                        let id = json_i32(item.get("id"), -1);
                                        (id >= 0
                                            && json_i32(item.get("line"), -1) == line as i32 + 1)
                                            .then(|| DebugGotoTarget {
                                                id,
                                                label: stamp_text(item.get("label"))
                                                    .unwrap_or_else(|| "?".to_owned()),
                                                line,
                                                column: (json_i32(item.get("column"), 1) - 1).max(0)
                                                    as u32,
                                            })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let found = DebugGotoTargets {
                            owner: self.native.owner,
                            epoch,
                            selection,
                            request,
                            thread,
                            targets,
                        };
                        DebugAnswer::GotoTargets(self.goto_current(&found).then_some(found))
                    }
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            Kind::Goto => {
                let answer = match outcome {
                    Ok(_) => DebugAnswer::Moved(self.state != DebugState::Ended),
                    Err(message) => DebugAnswer::Failed(message),
                };
                self.reply(id, answer);
            }
            _ => {}
        }
    }

    // The session is over: what waits for the host is answered as not done, and what was routed to it is let go of
    pub(super) fn native_end(&mut self) {
        for family in [Family::Data, Family::Instruction] {
            while let Some(queued) = self.native.queue_mut(family).pop_front() {
                self.reply(queued.host, family.done(false));
            }
            self.native.set_busy(family, false);
        }
        let in_flight: Vec<i64> = self
            .pending
            .iter()
            .filter(|(_, pending)| matches!(pending.kind, Kind::SetRows { .. }))
            .map(|(id, _)| *id)
            .collect();
        for id in in_flight {
            if let Some(Kind::SetRows { host, family, .. }) =
                self.pending.remove(&id).map(|pending| pending.kind)
            {
                self.reply(host, family.done(false));
            }
        }
        if let Some(target) = self.native.run.take() {
            // Once the program went on the host was told it did
            if target.placing {
                self.reply(target.host, DebugAnswer::RunToStarted(false));
            }
        }
        self.native.reverse.clear();
        self.native.reverse_open.clear();
    }
}

fn memory_of(body: &Value, count: i32) -> DebugAnswer {
    let address = stamp_text(body.get("address")).unwrap_or_default();
    let data = stamp_text(body.get("data")).unwrap_or_default();
    let unreadable = body
        .get("unreadableBytes")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let longest = ((count as usize + 2) / 3) * 4;
    if address.is_empty() || data.len() > longest || unreadable < 0 {
        return DebugAnswer::Failed("The debugger returned an invalid memory block.".to_owned());
    }
    let Some(bytes) = decode_base64(&data) else {
        return DebugAnswer::Failed("The debugger returned invalid memory bytes.".to_owned());
    };
    if bytes.len() > count as usize {
        return DebugAnswer::Failed("The debugger returned more memory than requested.".to_owned());
    }
    DebugAnswer::Memory(Some(DebugMemory {
        address,
        data: bytes,
        unreadable_bytes: unreadable,
    }))
}

// Standard base64 with its padding, nothing else but white space
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut accumulated, mut bits, mut seen, mut padding) = (0u32, 0u32, 0usize, 0usize);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                seen += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        seen += 1;
        accumulated = (accumulated << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulated >> bits) as u8);
            accumulated &= (1 << bits) - 1;
        }
    }
    (seen % 4 == 0 && padding <= 2).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_strict_and_bounded() {
        assert_eq!(decode_base64("AQID").as_deref(), Some(&[1, 2, 3][..]));
        assert_eq!(decode_base64("AQI=").as_deref(), Some(&[1, 2][..]));
        assert_eq!(decode_base64("AQ==").as_deref(), Some(&[1][..]));
        assert_eq!(decode_base64("AQI"), None);
        assert_eq!(decode_base64("AQ=A"), None);
        assert_eq!(decode_base64("A*ID"), None);
        assert_eq!(decode_base64("").as_deref(), Some(&[][..]));
    }

    #[test]
    fn addresses_compare_as_numbers_when_they_are() {
        assert!(same_instruction_address("0x10", "0X0010"));
        assert!(same_instruction_address("10", "0x10"));
        assert!(!same_instruction_address("0x10", "0x11"));
        assert!(same_instruction_address("main+4", "MAIN+4"));
    }
}
