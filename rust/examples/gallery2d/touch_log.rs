//! Input from TouchInputExample.Observe, before widget actions are drained.
use horizon::{
    input::{Event, Phase, PointerKind},
    prelude::*,
};
#[derive(Default)]
pub struct TouchLog {
    downs: usize,
    ups: usize,
    cancels: usize,
    mice: usize,
    dragging: Option<Vec2>,
    distance: f32,
    wheel: f32,
    keys: usize,
    escapes: usize,
    texts: usize,
    typed: String,
    chord: String,
    last: String,
}
impl TouchLog {
    pub fn note(&mut self, line: String) {
        println!("[TouchInput] {line}");
        self.last = line;
    }
    pub fn observe(&mut self, e: &Event) {
        let line = match &e.event {
            InputEvent::Pointer(p) => {
                let mouse = p.kind == PointerKind::Mouse;
                match p.phase {
                    Phase::Move => {
                        if mouse && let Some(from) = self.dragging.as_mut() {
                            self.distance += from.distance(p.position);
                            *from = p.position;
                        }
                        return;
                    }
                    Phase::Down => {
                        self.downs += 1;
                        if mouse {
                            self.mice += 1;
                            if p.button == MouseButton::Left {
                                self.dragging = Some(p.position);
                                self.distance = 0.;
                            }
                        }
                    }
                    Phase::Up => {
                        self.ups += 1;
                        if mouse && p.button == MouseButton::Left {
                            self.dragging = None;
                        }
                    }
                    Phase::Cancel => {
                        self.cancels += 1;
                        self.dragging = None;
                    }
                }
                format!(
                    "{:?} {:?} #{} {:?} at {:.0},{:.0}",
                    p.phase, p.kind, p.id, p.button, p.position.x, p.position.y
                )
            }
            InputEvent::Scroll(scroll) => {
                self.wheel += scroll.delta.y;
                format!(
                    "Scroll {:.2} at {:.0},{:.0}",
                    scroll.delta.y, e.mouse.x, e.mouse.y
                )
            }
            InputEvent::Key { key, down, .. } => {
                if *down {
                    self.keys += 1;
                    if *key == Key::Escape {
                        self.escapes += 1;
                    }
                    let m = e.modifiers;
                    self.chord = String::new();
                    for (on, name) in [
                        (m.control, "Ctrl+"),
                        (m.shift, "Shift+"),
                        (m.alt, "Alt+"),
                        (m.super_key, "Super+"),
                    ] {
                        if on {
                            self.chord.push_str(name);
                        }
                    }
                    self.chord.push_str(&format!("{key:?}"));
                }
                format!(
                    "Key{} {key:?} {:?}",
                    if *down { "Down" } else { "Up" },
                    e.modifiers
                )
            }
            InputEvent::Text(text) => {
                self.texts += 1;
                self.typed.push_str(text);
                if let Some((i, _)) = self.typed.char_indices().rev().nth(39) {
                    self.typed.drain(..i);
                }
                format!("Text {text:?}")
            }
            InputEvent::Focus(false) => {
                self.dragging = None;
                return;
            }
            _ => return,
        };
        self.note(line);
    }
    pub fn summary(&self) -> String {
        format!(
            "Down {} (mouse {})  up {}  cancel {}  drag {:.0}px  wheel {:.1}  keys {}  Esc {}  {}  text {} {}  {}",
            self.downs,
            self.mice,
            self.ups,
            self.cancels,
            self.distance,
            self.wheel,
            self.keys,
            self.escapes,
            self.chord,
            self.texts,
            self.typed,
            self.last
        )
    }
}
