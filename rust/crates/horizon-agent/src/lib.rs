//! Tools for a program that works on a project by itself: what its code means, what is wrong in it, its tests, its
//! debugger, its scenes and the game that runs.
//!
//! The project is open somewhere, normally in an editor, and that is where the tools answer from ([`Project`]): with the
//! text that isn't saved yet, the language servers that already run and the undo of the editor. A program that wants the
//! tools starts a small one that offers them by the Model Context Protocol ([`server`]). It passes each call on through a
//! pipe that only the same user can open ([`link`]).
//!
//! Which call is allowed is decided here ([`gate`]), not by the program that calls. Every answer has a limit, names
//! places as `file:line` and says how to get the rest.

pub mod answer;
pub mod catalog;
pub mod code;
pub mod docs;
pub mod edit;
pub mod files;
pub mod gate;
pub mod link;
pub mod outline;
pub mod place;
pub mod project;
pub mod reads;
pub mod server;
pub mod sheet;

pub use answer::{Answer, Lines, Part};
pub use catalog::{Does, Tool};
pub use code::Code;
pub use docs::Docs;
pub use files::Files;
pub use gate::{Gate, Mode, Verdict};
pub use link::{Cancel, Door, Found, Hello, Link};
pub use place::Folders;
pub use project::{Change, Changed, Level, NewText, NoServer, Problem, Project, Served};
pub use sheet::Sheet;
