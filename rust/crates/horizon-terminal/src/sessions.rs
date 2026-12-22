//! The tabs of a terminal panel kept and put back: the port of the C# `TerminalSessions`
//! (`Horizon.Terminal/Hosting/TerminalSessions.cs`).
//!
//! A session is which profile every pane had, the folder it was in (OSC 7 when the shell said, the one it started in
//! otherwise), the name a pane was given, how each tab was split and how far along the edges were, which tab was open
//! and what a tab was renamed to. [`Session`] is that as plain data. It is taken from the panes of a panel
//! ([`Session::capture`], through [`SessionPane`], over the [`SplitTree`] of each tab), compared with a panel without
//! making anything ([`Session::matches`]), written as HIDL (`let session = { current: 0, tabs: [...] }`, which Dusk
//! keeps in `sessions.hor` and Hex in its workspace file) and read back, and turned into a [`Restoration`], a plan of
//! the tabs to open.
//!
//! Nothing here starts anything. A restored session is data: its profiles are looked up by id and never run, a command
//! in a file is only ever the command of a profile the program already has, and a folder is only used when it exists.
//! The portable part has no dependencies; writing and reading the HIDL text is the `hidl` feature, which the web does
//! not need.

use crate::split_tree::{NodeId, SplitOrientation, SplitTree};

/// What a pane tells for its session: the id of its profile, the folder it is in, the name it was given.
pub trait SessionPane {
    /// The id of the pane's profile, `None` for one without.
    fn profile_id(&self) -> Option<&str>;
    /// The folder the pane is in (the last OSC 7 or the one it started in), `None` for the panel's own.
    fn working_directory(&self) -> Option<&str>;
    /// The name the pane was given, `None` for none.
    fn pane_name(&self) -> Option<&str>;
}

/// A pane as it is kept: its profile's id (empty for none), its folder with forward slashes (empty for none) and its name.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PaneRecord {
    pub profile: String,
    pub folder: String,
    pub name: Option<String>,
}

/// How a tab was split: a pane, or two halves with the share the first has.
#[derive(Clone, Debug, PartialEq)]
pub enum SessionNode {
    Pane(PaneRecord),
    Split {
        /// `Horizontal` is written "right" (the newcomer on the right), `Vertical` "down".
        orientation: SplitOrientation,
        /// The share of the room the first half has, kept to three decimals.
        ratio: f32,
        first: Box<SessionNode>,
        second: Box<SessionNode>,
    },
}

/// A tab: the name it was renamed to (empty for none) and how it was split.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionTab {
    pub title: String,
    pub tree: SessionNode,
}

/// The tabs of a panel and which was open.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Session {
    pub current: usize,
    pub tabs: Vec<SessionTab>,
}

/// The name of a split's direction in a file.
pub fn split_word(orientation: SplitOrientation) -> &'static str {
    match orientation {
        SplitOrientation::Horizontal => "right",
        SplitOrientation::Vertical => "down",
    }
}

/// A ratio as it is written, to three decimals (`MathF.Round(ratio, 3)`).
pub fn round_ratio(ratio: f32) -> f32 {
    (ratio * 1000.0).round_ties_even() / 1000.0
}

fn normalised(folder: Option<&str>) -> String {
    folder.unwrap_or_default().replace('\\', "/")
}

fn folder_matches(folder: Option<&str>, saved: &str) -> bool {
    let folder = folder.unwrap_or_default();
    folder.len() == saved.len()
        && folder
            .chars()
            .zip(saved.chars())
            .all(|(a, b)| (if a == '\\' { '/' } else { a }) == b)
}

fn capture_node<P: SessionPane>(tree: &SplitTree<P>, id: NodeId) -> Option<SessionNode> {
    if let Some(pane) = tree.content(id) {
        return Some(SessionNode::Pane(PaneRecord {
            profile: pane.profile_id().unwrap_or_default().to_owned(),
            folder: normalised(pane.working_directory()),
            name: pane.pane_name().map(str::to_owned),
        }));
    }
    let (first, second) = tree.children(id)?;
    Some(SessionNode::Split {
        orientation: tree.orientation(id)?,
        ratio: round_ratio(tree.ratio(id)),
        first: Box::new(capture_node(tree, first)?),
        second: Box::new(capture_node(tree, second)?),
    })
}

fn node_matches<P: SessionPane>(tree: &SplitTree<P>, id: NodeId, saved: &SessionNode) -> bool {
    match (tree.content(id), saved) {
        (Some(pane), SessionNode::Pane(record)) => {
            pane.profile_id().unwrap_or_default() == record.profile
                && folder_matches(pane.working_directory(), &record.folder)
                && pane.pane_name() == record.name.as_deref()
        }
        (
            None,
            SessionNode::Split {
                orientation,
                ratio,
                first,
                second,
            },
        ) => match (tree.children(id), tree.orientation(id)) {
            (Some((a, b)), Some(own)) => {
                own == *orientation
                    && round_ratio(tree.ratio(id)) == *ratio
                    && node_matches(tree, a, first)
                    && node_matches(tree, b, second)
            }
            _ => false,
        },
        _ => false,
    }
}

/// A tab as a panel has it, to be kept: the name it was renamed to and its panes.
pub struct TabView<'a, P> {
    /// What the tab was renamed to, `None` for the name it makes itself.
    pub renamed: Option<&'a str>,
    pub tree: &'a SplitTree<P>,
}

impl Session {
    /// Copies the persisted fields of a panel once, after a change. A tab with nothing in it is left out, and the
    /// current one is the panel's (0 for none).
    pub fn capture<'a, P: SessionPane + 'a>(
        current: Option<usize>,
        tabs: impl IntoIterator<Item = TabView<'a, P>>,
    ) -> Self {
        let tabs = tabs
            .into_iter()
            .filter_map(|tab| {
                let root = tab.tree.root()?;
                Some(SessionTab {
                    title: tab.renamed.unwrap_or_default().to_owned(),
                    tree: capture_node(tab.tree, root)?,
                })
            })
            .collect();
        Self {
            current: current.unwrap_or(0),
            tabs,
        }
    }

    /// Whether a panel still has exactly what this session holds: the same fields [`write`](Self::write) writes, and
    /// nothing is made to find out. A ratio matches to the three decimals it is written with.
    pub fn matches<'a, P: SessionPane + 'a>(
        &self,
        current: Option<usize>,
        tabs: impl IntoIterator<Item = TabView<'a, P>>,
    ) -> bool {
        if current.unwrap_or(0) != self.current {
            return false;
        }
        let mut at = 0;
        for tab in tabs {
            let Some(root) = tab.tree.root() else {
                continue;
            };
            let Some(saved) = self.tabs.get(at) else {
                return false;
            };
            at += 1;
            if tab.renamed.unwrap_or_default() != saved.title
                || !node_matches(tab.tree, root, &saved.tree)
            {
                return false;
            }
        }
        at == self.tabs.len()
    }
}

// ----- Putting a session back, as a plan --------------------------------------------------------------------------------

/// A pane to open: the profile (by its id in the list the program has, `None` for the usual one), the folder (only one
/// that exists, `None` for the panel's own) and the name it had.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PanePlan {
    pub profile: Option<String>,
    pub folder: Option<String>,
    pub name: Option<String>,
}

/// How a tab is to be divided once it is open.
#[derive(Clone, Debug, PartialEq)]
pub enum SplitPlan {
    Pane(PanePlan),
    Split {
        orientation: SplitOrientation,
        /// The share of the first half, kept between 0.05 and 0.95.
        ratio: f32,
        first: Box<SplitPlan>,
        second: Box<SplitPlan>,
    },
}

/// A tab to open: the name it was renamed to, `None` for none, and its panes.
#[derive(Clone, Debug, PartialEq)]
pub struct TabPlan {
    pub title: Option<String>,
    pub tree: SplitPlan,
}

/// The tabs of a session to open after whatever a panel already has, and which of them is to be selected (a place among
/// these, not among the tabs the panel had).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Restoration {
    pub tabs: Vec<TabPlan>,
    pub current: usize,
}

impl PaneRecord {
    fn plan(
        &self,
        profile_called: &dyn Fn(&str) -> Option<String>,
        folder_exists: &dyn Fn(&str) -> bool,
    ) -> PanePlan {
        PanePlan {
            profile: if self.profile.is_empty() {
                None
            } else {
                profile_called(&self.profile)
            },
            folder: (!self.folder.is_empty() && folder_exists(&self.folder))
                .then(|| self.folder.clone()),
            name: self.name.clone().filter(|name| !name.is_empty()),
        }
    }
}

impl SessionNode {
    /// The pane at the top left of it, which is the one a tab starts as.
    pub fn first_pane(&self) -> &PaneRecord {
        match self {
            Self::Pane(record) => record,
            Self::Split { first, .. } => first.first_pane(),
        }
    }

    fn plan(
        &self,
        profile_called: &dyn Fn(&str) -> Option<String>,
        folder_exists: &dyn Fn(&str) -> bool,
    ) -> SplitPlan {
        match self {
            Self::Pane(record) => SplitPlan::Pane(record.plan(profile_called, folder_exists)),
            Self::Split {
                orientation,
                ratio,
                first,
                second,
            } => SplitPlan::Split {
                orientation: *orientation,
                ratio: ratio.clamp(0.05, 0.95),
                first: Box::new(first.plan(profile_called, folder_exists)),
                second: Box::new(second.plan(profile_called, folder_exists)),
            },
        }
    }
}

impl Session {
    /// What to open for this session: every tab (a session with none gives `None`), its panes' profiles looked up
    /// through `profile_called` (which gives the id of the profile a program has, or nothing: a profile that is not
    /// there any more is the usual one), a folder only where `folder_exists` says it is there, the edges at the shares
    /// they were at. Nothing is opened, started or run by this.
    pub fn restoration(
        &self,
        profile_called: &dyn Fn(&str) -> Option<String>,
        folder_exists: &dyn Fn(&str) -> bool,
    ) -> Option<Restoration> {
        if self.tabs.is_empty() {
            return None;
        }
        let tabs: Vec<TabPlan> = self
            .tabs
            .iter()
            .map(|tab| TabPlan {
                title: Some(tab.title.clone()).filter(|title| !title.is_empty()),
                tree: tab.tree.plan(profile_called, folder_exists),
            })
            .collect();
        let current = self.current.min(tabs.len() - 1);
        Some(Restoration { tabs, current })
    }
}

// ----- As HIDL -------------------------------------------------------------------------------------------------------------

#[cfg(feature = "hidl")]
mod hidl_text {
    use super::{PaneRecord, Session, SessionNode, SessionTab, split_word};
    use crate::split_tree::SplitOrientation;
    use horizon_hidl::Value;

    fn text<'a>(of: &'a Value, key: &str) -> Option<&'a str> {
        match of.get(key) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        }
    }

    fn node_value(node: &SessionNode) -> Value {
        match node {
            SessionNode::Pane(pane) => {
                let mut leaf = vec![
                    ("profile".to_owned(), Value::String(pane.profile.clone())),
                    ("folder".to_owned(), Value::String(pane.folder.clone())),
                ];
                if let Some(name) = &pane.name {
                    leaf.push(("name".to_owned(), Value::String(name.clone())));
                }
                Value::Object(leaf)
            }
            SessionNode::Split {
                orientation,
                ratio,
                first,
                second,
            } => Value::Object(vec![
                (
                    "split".to_owned(),
                    Value::String(split_word(*orientation).to_owned()),
                ),
                ("ratio".to_owned(), Value::Number(f64::from(*ratio))),
                ("first".to_owned(), node_value(first)),
                ("second".to_owned(), node_value(second)),
            ]),
        }
    }

    /// The pane at the left of a node, following `first` as long as there is one (`FirstLeaf`).
    fn first_leaf(node: &Value) -> &Value {
        match node.get("first") {
            Some(first @ Value::Object(_)) => first_leaf(first),
            _ => node,
        }
    }

    fn pane_of(leaf: &Value, named: bool) -> PaneRecord {
        PaneRecord {
            profile: text(leaf, "profile").unwrap_or_default().to_owned(),
            folder: text(leaf, "folder").unwrap_or_default().to_owned(),
            name: if named {
                text(leaf, "name").map(str::to_owned)
            } else {
                None
            },
        }
    }

    /// A node as a file says it. A split missing a half is not one, as the C# `Grow` has it: with a first half and no
    /// second it is the pane at the left of the first, with neither it is a pane of its own fields, and either way the
    /// pane has no name (a node that says `split` is not a pane that is named).
    fn node_of(node: &Value) -> SessionNode {
        if text(node, "split").is_none() {
            return SessionNode::Pane(pane_of(node, true));
        }
        match (node.get("first"), node.get("second")) {
            (Some(first @ Value::Object(_)), Some(second @ Value::Object(_))) => {
                SessionNode::Split {
                    orientation: if text(node, "split") == Some("down") {
                        SplitOrientation::Vertical
                    } else {
                        SplitOrientation::Horizontal
                    },
                    // A share nobody wrote is the even one a split starts with
                    ratio: match node.get("ratio") {
                        Some(Value::Number(share)) => *share as f32,
                        _ => 0.5,
                    },
                    first: Box::new(node_of(first)),
                    second: Box::new(node_of(second)),
                }
            }
            _ => SessionNode::Pane(pane_of(first_leaf(node), false)),
        }
    }

    impl Session {
        /// The session as the object a file declares, the tabs and the tree of every one of them.
        pub fn to_value(&self) -> Value {
            let tabs = self
                .tabs
                .iter()
                .map(|SessionTab { title, tree }| {
                    Value::Object(vec![
                        ("title".to_owned(), Value::String(title.clone())),
                        ("tree".to_owned(), node_value(tree)),
                    ])
                })
                .collect();
            Value::Object(vec![
                ("current".to_owned(), Value::Number(self.current as f64)),
                ("tabs".to_owned(), Value::Array(tabs)),
            ])
        }

        /// The session as a file of its own (`Write`): a comment, `#define dusk` and `let session = { ... };`.
        pub fn write(&self) -> String {
            format!(
                "// The tabs that were open when the terminal last closed, put back as it starts (restore_sessions in settings.hor).\n#define dusk\n\nlet session = {};\n",
                horizon_hidl::write_value(&self.to_value())
            )
        }

        /// The session as the text of an object, for whoever puts it in a file of their own (`Object`).
        pub fn object(&self) -> String {
            horizon_hidl::write_value(&self.to_value())
        }

        /// The session a value holds: a list of tabs where each has a `tree` that is an object (the others are left
        /// out), `None` for a value that is not an object; one with no tabs is a session with none to open. A `current` that is no number is the first
        /// tab, a negative one too.
        pub fn from_value(value: &Value) -> Option<Self> {
            if !matches!(value, Value::Object(_)) {
                return None;
            }
            let no_tabs = Vec::new();
            let listed = match value.get("tabs") {
                Some(Value::Array(listed)) => listed,
                _ => &no_tabs,
            };
            let tabs: Vec<SessionTab> = listed
                .iter()
                .filter_map(|tab| {
                    let tree = tab
                        .get("tree")
                        .filter(|tree| matches!(tree, Value::Object(_)))?;
                    Some(SessionTab {
                        title: text(tab, "title").unwrap_or_default().to_owned(),
                        tree: node_of(tree),
                    })
                })
                .collect();
            let current = match value.get("current") {
                Some(Value::Number(at)) if *at > 0.0 => *at as usize,
                _ => 0,
            };
            Some(Self { current, tabs })
        }

        /// The session a sessions file declares, `None` for one that does not read (a mistake in it, no `session`, one
        /// that is no object). The file is read as data: nothing in it can call the host.
        pub fn read(text: &str) -> Option<Self> {
            // Only the legacy Dusk header may precede the declaration.
            // Parsing a workspace must not evaluate even host-free HIDL code.
            let mut body = text.trim_start_matches('\u{feff}').trim_start();
            while body.starts_with("//") {
                body = body.split_once('\n')?.1.trim_start();
            }
            if body.starts_with('#') {
                let (header, rest) = body.split_once('\n')?;
                if header.trim_end() != "#define dusk" {
                    return None;
                }
                body = rest;
            }
            Self::from_value(&horizon_hidl::read_data("session", body).ok()?)
        }
    }
}
