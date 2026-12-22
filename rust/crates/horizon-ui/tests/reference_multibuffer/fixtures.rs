//! Fixtures of `reference_multibuffer.rs`: the documents and the excerpts the C# `MultibufferTests`
//! (`Horizon.Tests/UI/MultibufferTests.cs`) make, and a way to put keys and text into a `MultibufferEditor` the way
//! the runtime does, with nothing but the widget's own `event`.
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers};
use horizon_text::TextDocument;
use horizon_ui::multibuffer::{MultibufferExcerpt, SharedDocument, UiMultibuffer, shared_document};
use horizon_ui::{EventCtx, Widget};

/// `MultibufferTests.Doc`: a document with this text.
pub fn doc(text: &str) -> SharedDocument {
    shared_document(TextDocument::from_text(text))
}

/// `UIMultibuffer.AddExcerpt(doc, title, path, start, end)`: the excerpt of the lines `start` to `end` of a document.
pub fn excerpt(
    document: &SharedDocument,
    title: &str,
    path: &str,
    start: usize,
    end: usize,
) -> MultibufferExcerpt {
    MultibufferExcerpt::new(document.clone(), title, Some(path.to_owned()), start, end)
}

/// A multibuffer over the excerpts given as `(document, title, path, start, end)`, in order.
pub fn buffer_of(excerpts: &[(&SharedDocument, &str, &str, usize, usize)]) -> UiMultibuffer {
    let mut buffer = UiMultibuffer::new();
    for (document, title, path, start, end) in excerpts {
        buffer.add_excerpt(excerpt(document, title, path, *start, *end));
    }
    buffer
}

/// `Assert.Equal((doc, line), mb.VirtualLineToSource(v))`: whether a row of code shows this line of this document.
/// Documents are the same document when they are the same handle.
pub fn shows(buffer: &UiMultibuffer, row: usize, document: &SharedDocument, line: usize) -> bool {
    buffer
        .document_at(row)
        .is_some_and(|(shown, at)| Rc::ptr_eq(&shown, document) && at == line)
}

/// The text of a line of a shared document.
pub fn line_of(document: &SharedDocument, line: usize) -> String {
    document.borrow().line_at(line).to_owned()
}

/// What `UIKeyboard.BACKSPACE` is to the runtime: the key.
pub const BACKSPACE: Key = Key::Backspace;

/// An editor's bounds in the tests, big enough for every row of the fixtures.
pub fn editor_bounds() -> Rect {
    Rect::new(0.0, 0.0, 640.0, 480.0)
}

/// An event context for a focused widget with the keyboard, the way a `Ui` gives one while it dispatches.
pub fn focused_context() -> EventCtx {
    EventCtx::new(
        editor_bounds(),
        editor_bounds(),
        true,
        true,
        false,
        true,
        Font::mono(),
    )
}

fn event_of(event: InputEvent) -> Event {
    Event {
        time: 0.0,
        event,
        modifiers: Modifiers::default(),
        mouse: Vec2::ZERO,
    }
}

/// `MultibufferEditor.OnTextInput(char)`: a typed character sent to the focused widget.
pub fn type_into(widget: &mut impl Widget, typed: char) {
    let mut ctx = focused_context();
    widget.event(&mut ctx, &event_of(InputEvent::Text(typed.to_string())));
}

/// `MultibufferEditor.OnTextInput(UIKeyboard.BACKSPACE)`: a key pressed and held for one event.
pub fn press(widget: &mut impl Widget, key: Key) {
    let mut ctx = focused_context();
    widget.event(
        &mut ctx,
        &event_of(InputEvent::Key {
            key,
            down: true,
            repeat: false,
        }),
    );
}
