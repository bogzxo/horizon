//! Opt-in functional diagnostics for the isolated desktop runner.
//! Never log document contents, typed text or clipboard payloads.
use horizon::input::{InputEvent, InputState};
use horizon::ui::{Action, Ui, WidgetId};

pub fn report(ui: &Ui, input: &InputState, actions: &[(WidgetId, Action)]) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("HORIZON_DESKTOP_TRACE").is_some()) {
        return;
    }
    let name = |id: Option<WidgetId>| id.and_then(|id| ui.name(id)).unwrap_or("-");
    for event in input.events() {
        match &event.event {
            InputEvent::Pointer(p) => {
                let hit = ui.hit_test(p.position);
                eprintln!(
                    "desktop pointer {:?} {:?} at={:?} hit={} id={hit:?} bounds={:?} focus={} captured={} active={}",
                    p.phase,
                    p.button,
                    p.position,
                    name(hit),
                    hit.and_then(|id| ui.bounds(id)),
                    name(ui.focused()),
                    name(ui.captured()),
                    input.focused,
                );
            }
            InputEvent::Focus(focused) => eprintln!("desktop window active={focused}"),
            InputEvent::Text(text) if text.chars().any(|ch| !ch.is_control()) => eprintln!(
                "desktop text bytes={} focus={}",
                text.len(),
                name(ui.focused())
            ),
            InputEvent::Key {
                key:
                    key @ (horizon::input::Key::Enter
                    | horizon::input::Key::Escape
                    | horizon::input::Key::Tab),
                down,
                ..
            } => eprintln!(
                "desktop key {key:?} down={down} focus={}",
                name(ui.focused())
            ),
            _ => {}
        }
    }
    for (id, action) in actions {
        let source = name(Some(*id));
        match action {
            Action::Submitted(_) => eprintln!("desktop action source={source} submitted"),
            Action::Custom(_) => eprintln!("desktop action source={source} custom"),
            _ => eprintln!("desktop action source={source} {action:?}"),
        }
    }
}
