use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers};
use horizon_ui::controls::TextBox;
use horizon_ui::{EventCtx, Widget};

fn font() -> Font {
    Font::mono()
}

fn bounds() -> Rect {
    Rect::new(0.0, 0.0, 300.0, 40.0)
}

fn ctx() -> EventCtx {
    EventCtx::new(
        bounds(),
        Rect::new(0.0, 0.0, 800.0, 600.0),
        true,
        true,
        false,
        true,
        font(),
    )
}

fn key_down(key: Key) -> Event {
    Event {
        time: 0.1,
        event: InputEvent::Key {
            key,
            down: true,
            repeat: false,
        },
        modifiers: Modifiers::default(),
        mouse: Vec2::ZERO,
    }
}

fn composition(text: &str) -> Event {
    Event {
        time: 0.1,
        event: InputEvent::Composition {
            text: text.to_string(),
            cursor: None,
        },
        modifiers: Modifiers::default(),
        mouse: Vec2::ZERO,
    }
}

#[test]
fn escape_precedence_take_key_then_handler_then_composition() {
    // take_key wins and captures owner state.
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen_take = seen.clone();
    let seen_handler = seen.clone();
    let mut tb = TextBox::new("hello");
    tb.set_take_key(move |key| {
        seen_take.borrow_mut().push(format!("take:{key:?}"));
        true
    });
    tb.set_on_escape_pressed(move || {
        seen_handler.borrow_mut().push("escape".to_string());
        true
    });
    assert!(tb.on_escape());
    assert_eq!(&*seen.borrow(), &["take:Escape".to_string()]);

    // take_key declines, handler runs.
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen_take = seen.clone();
    let seen_handler = seen.clone();
    let mut tb = TextBox::new("hello");
    tb.set_take_key(move |_key| {
        seen_take.borrow_mut().push("take".to_string());
        false
    });
    tb.set_on_escape_pressed(move || {
        seen_handler.borrow_mut().push("escape".to_string());
        true
    });
    assert!(tb.on_escape());
    assert_eq!(&*seen.borrow(), &["take".to_string(), "escape".to_string()]);

    // neither handles: composition is cancelled (real fallback).
    let mut tb = TextBox::new("hello");
    let mut c = ctx();
    tb.event(&mut c, &composition("漢"));
    assert!(tb.has_composition());
    assert!(tb.on_escape());
    assert!(!tb.has_composition());
}

#[test]
fn escape_key_event_uses_precedence_and_owner_capture() {
    let calls = Rc::new(Cell::new(0u32));
    let handler_calls = Rc::new(Cell::new(0u32));
    let calls_take = calls.clone();
    let calls_handler = handler_calls.clone();

    let mut tb = TextBox::new("hello");
    // Make composition active so fallback would be observable if hooks didn't consume.
    let mut c = ctx();
    tb.event(&mut c, &composition("漢"));
    assert!(tb.has_composition());

    tb.set_take_key(move |_key| {
        calls_take.set(calls_take.get() + 1);
        true
    });
    tb.set_on_escape_pressed(move || {
        calls_handler.set(calls_handler.get() + 1);
        true
    });

    let mut c = ctx();
    tb.event(&mut c, &key_down(Key::Escape));
    assert_eq!(calls.get(), 1);
    assert_eq!(handler_calls.get(), 0);
    assert!(
        tb.has_composition(),
        "take_key consumed Escape; composition must remain"
    );
    assert_eq!(tb.text(), "hello");
}

#[test]
fn escape_key_event_handler_can_consume_before_composition() {
    let mut tb = TextBox::new("hello");
    let mut c = ctx();
    tb.event(&mut c, &composition("漢"));
    assert!(tb.has_composition());

    let called = Rc::new(Cell::new(false));
    let called2 = called.clone();
    tb.set_take_key(|_key| false);
    tb.set_on_escape_pressed(move || {
        called2.set(true);
        true
    });

    let mut c = ctx();
    tb.event(&mut c, &key_down(Key::Escape));
    assert!(called.get());
    assert!(
        tb.has_composition(),
        "handler consumed Escape; composition must remain"
    );
}

#[test]
fn escape_key_event_falls_back_to_composition_cancel() {
    let mut tb = TextBox::new("hello");
    let mut c = ctx();
    tb.event(&mut c, &composition("漢"));
    assert!(tb.has_composition());

    tb.set_take_key(|_key| false);
    tb.set_on_escape_pressed(|| false);

    let mut c = ctx();
    tb.event(&mut c, &key_down(Key::Escape));
    assert!(!tb.has_composition());
    assert_eq!(tb.text(), "hello");
}

#[test]
fn disabled_textbox_ignores_escape_key_event() {
    let called = Rc::new(Cell::new(0u32));
    let called2 = called.clone();
    let mut tb = TextBox::new("hello");
    tb.enabled = false;
    tb.set_take_key(move |_key| {
        called2.set(called2.get() + 1);
        true
    });

    let mut c = ctx();
    tb.event(&mut c, &key_down(Key::Escape));
    assert_eq!(called.get(), 0, "disabled widget must not run key hooks");
}
