//! The HIDL parts of a terminal application: the REPL as a program of a pane ([`repl`]) and the plugins of an
//! application ([`plugin`]). They need the `hidl` feature, and nothing in them starts until the host asks.

pub mod guard;
pub mod host_api;
pub mod plugin;
pub mod repl;

pub use guard::Guard;
pub use host_api::{
    ApiFunction, BlockInfo, Direction, HostError, HostMembers, HostMessage, HostSettings, MemorySettings,
    PluginChange, SETTLE_SECONDS, SplitKind, Taken, TerminalHostCore, TerminalHostOptions,
    TerminalPanel, TerminalView, TuiPlace, TuiTarget,
};
pub use plugin::{ApiMember, CALL_LIMIT, HOOKS, PluginHost, TerminalApi, TerminalPlugin};
pub use repl::{
    HidlHost, HidlRepl, HostCall, OutputSink, coloured, depth, hidl_repl, hidl_repl_in,
};
