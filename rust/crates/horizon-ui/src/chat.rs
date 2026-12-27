//! The parts of a window for chats, between people, with a program or with an agent. They know nothing of who says something
//! there: whoever has them hands over plain rows and words, and they answer with what the person wants.

mod list;

pub use list::{ChatGroup, ChatList, ChatListEvent, ChatRow, ChatSummary, ChatWords};
