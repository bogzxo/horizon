//! Which call is allowed. It is decided where the project is open, because not every program that calls asks its person.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::catalog::{Does, Tool};

/// What the person has allowed a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// It reads and makes a plan.
    #[default]
    Plan,
    /// It asks before it changes or runs something.
    Ask,
    /// It changes files and asks before it runs something.
    Edit,
    /// It changes files and runs what belongs to the project. A second model of its maker looks at its own commands, and the person is
    /// asked about code of the caller.
    Judged,
    /// It does everything.
    Free,
}

/// What comes of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Go,
    /// The person is asked. A yes counts for all calls of that kind if `once` is true, else only for this one.
    Ask { once: bool },
    /// No, and why.
    No(&'static str),
}

/// What a chat may do, and what its person has said yes to.
#[derive(Debug, Clone, Default)]
pub struct Gate {
    pub mode: Mode,
    /// Whether the folder is trusted. If it isn't, everything that could run code of the folder waits.
    pub trusted: bool,
    allowed: HashSet<&'static str>,
}

/// What a yes to a change covers for the rest of a chat.
const CHANGES: &str = "changes";
const UNTRUSTED: &str = "This folder isn't trusted, so the tools only read here. The person can trust it in Hex.";
const PLANNING: &str = "This chat only plans. Say what you would do, the person can then let you do it.";

impl Gate {
    #[must_use]
    pub fn new(mode: Mode, trusted: bool) -> Self {
        Self { mode, trusted, allowed: HashSet::new() }
    }

    #[must_use]
    pub fn judge(&self, tool: &Tool, does: Does) -> Verdict {
        if does == Does::Look {
            return Verdict::Go;
        }
        if !self.trusted {
            return Verdict::No(UNTRUSTED);
        }
        match (self.mode, does) {
            (Mode::Plan, _) => Verdict::No(PLANNING),
            (Mode::Free, _) | (Mode::Edit | Mode::Judged, Does::Change) | (Mode::Judged, Does::Run) => Verdict::Go,
            (_, Does::Change | Does::Run) if self.allowed.contains(kind_of(tool, does)) => Verdict::Go,
            (_, Does::Change | Does::Run) => Verdict::Ask { once: true },
            _ => Verdict::Ask { once: false },
        }
    }

    /// Whether the person has said yes to calls like this one.
    #[must_use]
    pub fn was_allowed(&self, tool: &Tool, does: Does) -> bool {
        self.trusted && matches!(does, Does::Change | Does::Run) && self.allowed.contains(kind_of(tool, does))
    }

    /// The person said yes to calls like this one, for the rest of the chat.
    pub fn allow(&mut self, tool: &Tool, does: Does) {
        self.allowed.insert(kind_of(tool, does));
    }
}

fn kind_of(tool: &Tool, does: Does) -> &'static str {
    if does == Does::Change { CHANGES } else { tool.runs() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{find, offered};

    fn judge(gate: &Gate, name: &str, does: Does) -> Verdict {
        gate.judge(find(name).expect("it is there"), does)
    }

    #[test]
    fn a_chat_that_plans_and_a_folder_without_trust_only_read() {
        for gate in [Gate::new(Mode::Plan, true), Gate::new(Mode::Free, false)] {
            for tool in offered(true) {
                assert_eq!(gate.judge(tool, Does::Look), Verdict::Go);
                for does in [Does::Change, Does::Run, Does::Ask] {
                    assert!(matches!(gate.judge(tool, does), Verdict::No(_)), "{}", tool.name);
                }
            }
        }
    }

    #[test]
    fn a_yes_counts_for_one_kind_and_never_for_code_of_the_caller() {
        let mut gate = Gate::new(Mode::Edit, true);
        assert_eq!(judge(&gate, "edit_file", Does::Change), Verdict::Go);
        assert_eq!(judge(&gate, "play", Does::Run), Verdict::Ask { once: true });
        gate.allow(find("play").expect("it is there"), Does::Run);
        assert_eq!(judge(&gate, "send_input", Does::Run), Verdict::Go);
        assert_eq!(judge(&gate, "run_tests", Does::Run), Verdict::Ask { once: true });
        assert_eq!(judge(&gate, "evaluate", Does::Ask), Verdict::Ask { once: false });
        let mut asks = Gate::new(Mode::Ask, true);
        assert_eq!(judge(&asks, "edit_file", Does::Change), Verdict::Ask { once: true });
        asks.allow(find("edit_file").expect("it is there"), Does::Change);
        assert_eq!((judge(&asks, "scene_edit", Does::Change), judge(&asks, "play", Does::Run)), (Verdict::Go, Verdict::Ask { once: true }));
        let judged = Gate::new(Mode::Judged, true);
        assert_eq!((judge(&judged, "edit_file", Does::Change), judge(&judged, "run_tests", Does::Run)), (Verdict::Go, Verdict::Go));
        assert_eq!(judge(&judged, "evaluate", Does::Ask), Verdict::Ask { once: false });
        assert_eq!(judge(&Gate::new(Mode::Free, true), "evaluate", Does::Ask), Verdict::Go);
    }
}
