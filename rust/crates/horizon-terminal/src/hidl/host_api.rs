//! The host of the terminal plugins, ready to be used by an application: [`TerminalHostCore`] keeps the commands,
//! profiles, history, output rules and problem matchers a plugin changes through the terminal object, and the
//! application supplies the rest through [`TerminalPanel`] (tabs, panes, the places a list or a question is shown),
//! [`TerminalView`] (the focused terminal) and [`HostSettings`] (where the settings are kept).
//!
//! Every member of the terminal object is in [`spec`], the table the C# host's `CoreApi` and `BlocksFunctions` are in
//! Rust. A call is checked, answered or refused with a [`HostError`] that says why, and what the application has no way
//! of doing is [`HostError::Unsupported`] and not something that looks as if it worked.

mod bridge;
mod core;
mod error;
mod members;
mod panel;
mod reload;
pub mod spec;

pub use self::core::{HostMessage, PUMP_LIMIT, TerminalHostCore, TerminalHostOptions, platform};
pub use self::error::HostError;
pub use self::members::HostMembers;
pub use self::reload::{PluginChange, SETTLE_SECONDS, Taken};
pub use self::panel::{
    BlockInfo, Direction, HostSettings, MemorySettings, SplitKind, TerminalPanel, TerminalView,
    TuiPlace, TuiTarget,
};
pub use self::spec::ApiFunction;
