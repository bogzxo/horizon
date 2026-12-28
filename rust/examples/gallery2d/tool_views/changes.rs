//! A view like the one for the changes of a repository: a row that says what holds, a text of several lines, the main button with
//! the other ways to do it, a list with a graph beside it, and a question.

use std::rc::Rc;

use horizon_ui::EventCtx;
use horizon_ui::controls::{RowFace, Tool};
use horizon_ui::lists::{Lead, LineGraph, ListLine, lane_ink};
use horizon_ui::look::{Family, Icon, Ink, Variant};
use horizon_ui::menus::MenuEntries;
use horizon_ui::notices::{NoticeCard, Pressed, Words};
use horizon_ui::theme::Tone;
use horizon_ui::view::{Area, Asks, Parts, Rows, Said, ViewModel};

/// Each commit with its lane, whether it is a merge, and what leads on below it.
const COMMITS: [(&str, usize, bool, &[(usize, usize, usize)]); 6] = [
    ("Bring the sounds of the gate in", 0, true, &[(0, 0, 0), (0, 1, 1)]),
    ("A lamp above the door", 0, false, &[(0, 0, 0), (1, 1, 1)]),
    ("The gate has a sound of its own", 1, false, &[(0, 0, 0), (1, 1, 1)]),
    ("Louder steps on wood", 1, false, &[(0, 0, 0), (1, 0, 1)]),
    ("A door that opens", 0, false, &[(0, 0, 0)]),
    ("Begin the yard", 0, false, &[]),
];

#[derive(Default)]
pub struct Changes {
    message: String,
    /// What was written before, the newest first, and which of them is shown.
    before: Vec<String>,
    shown: Option<usize>,
    branch: usize,
    asks_first: bool,
    /// Each question is another one.
    asked: u64,
    chosen: Option<usize>,
    asks: Asks,
}

const BRANCHES: [&str; 3] = ["main", "sounds/gate", "release-0.1"];

impl Changes {
    fn save(&mut self) {
        if self.message.trim().is_empty() {
            self.asks.keyboard("message");
        } else {
            self.before.insert(0, std::mem::take(&mut self.message));
            self.shown = None;
        }
    }

    fn lines() -> Vec<ListLine> {
        let commits = COMMITS.iter().enumerate();
        commits
            .map(|(at, &(name, lane, is_ring, leads))| {
                let lead = |&(from, to, color): &(usize, usize, usize)| Lead { from, to, color };
                let leads = leads.iter().map(lead).collect();
                ListLine {
                    name: name.to_owned(),
                    labels: if at == 0 { vec![("main".to_owned(), lane_ink(0))] } else { Vec::new() },
                    says: vec![(format!("{} h", at + 1), Tone::Neutral)],
                    graph: Some(Rc::new(LineGraph { lanes: 2, lane, color: lane, is_large: at == 0, is_ring, leads })),
                    ..ListLine::default()
                }
            })
            .collect()
    }
}

impl ViewModel for Changes {
    /// The number of a branch, or of a way to save.
    type Pick = (&'static str, usize);

    fn build(&self, parts: &mut Parts) {
        parts.head("head", "Changes", Vec::new());
        parts.row(
            "branch",
            RowFace {
                icon: Some(Icon::BRANCH),
                words: vec![(BRANCHES[self.branch].to_owned(), Ink::Kind(Family::Script))],
                says: ("2 commits to push, none to pull".to_owned(), Tone::Neutral),
                says_in_short: "2 to push".to_owned(),
                is_live: true,
                tip: "Switch Branch".to_owned(),
                ..RowFace::default()
            },
        );
        let area = Area { text: &self.message, of: "yard", hint: "Message", is_code: true, recalls: true, ..Area::default() };
        parts.area("message", area);
        let commit = Tool::new("commit", "Commit All").with_variant(Variant::Primary).with_keys("Ctrl+Enter");
        let ways = Tool::arrow("ways").with_variant(Variant::Primary).with_tip("Other Ways to Commit");
        let discard = Tool::new("discard", "Discard").with_variant(Variant::Secondary);
        parts.actions("commit", vec![commit, ways, discard]);
        parts.rule("rule");
        parts.list("commits", Rows::new(Rc::new(Self::lines())).chosen(self.chosen));
        if self.asks_first {
            parts.notice("question", self.asked, true, || {
                let words = Words::of("Discard all changes?\nThis can't be undone.");
                let choices = vec!["Discard".to_owned(), "Cancel".to_owned()];
                NoticeCard::new(words, Icon::WARNING, Tone::Warning).with_choices(choices).that_asks(Some(1))
            });
        }
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match (part, said) {
            ("message", Said::Typed(text)) => self.message = text,
            ("message", Said::Left { is_up }) => {
                let next = match self.shown {
                    None if is_up => Some(0),
                    Some(at) if is_up => Some(at + 1),
                    at => at.and_then(|at| at.checked_sub(1)),
                };
                if let Some(text) = next.and_then(|at| self.before.get(at)) {
                    self.message.clone_from(text);
                    self.shown = next;
                }
            }
            ("branch", Said::Pressed(_)) => self.branch = (self.branch + 1) % BRANCHES.len(),
            ("commit", Said::Pressed(id)) => match id.as_str() {
                "commit" => self.save(),
                "ways" => self.asks.menu("commit", 1),
                _ => (self.asks_first, self.asked) = (true, self.asked + 1),
            },
            ("question", Said::Answered(pressed)) => {
                self.asks_first = false;
                if pressed == Pressed::Choice(0) {
                    self.message.clear();
                }
            }
            ("commits", Said::Chose(at)) => self.chosen = at,
            _ => {}
        }
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }

    fn menu(&self, part: &'static str, _at: Option<usize>) -> MenuEntries<Self::Pick> {
        let mut menu = MenuEntries::new();
        match part {
            "branch" => {
                for (at, name) in BRANCHES.into_iter().enumerate() {
                    menu.add(name, ("branch", at)).checked = at == self.branch;
                }
            }
            "commit" => {
                for (at, says) in ["Commit and Push", "Amend the Last Commit"].into_iter().enumerate() {
                    menu.add(says, ("commit", at));
                }
            }
            _ => {}
        }
        menu
    }

    fn picked(&mut self, (part, at): Self::Pick, _ctx: &mut EventCtx) {
        if part == "branch" { self.branch = at } else { self.save() }
    }
}
