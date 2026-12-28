//! A package is made without the mouse, what can't be made says why, and nothing lies over anything else.

use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton};

use super::*;
use crate::accessibility::Role;

const USUAL: Rect = Rect::new(0.0, 0.0, 1000.0, 600.0);
const LEAST: Rect = Rect::new(0.0, 0.0, 760.0, 470.0);

fn place(id: &str, name: &str, refuses: bool) -> PublishPlace {
    PublishPlace {
        id: id.to_owned(),
        name: name.to_owned(),
        says: "A folder with a program, 64 bit".to_owned(),
        end: if refuses { "needs a Mac" } else { "96 MB" }.to_owned(),
        refuses,
        button: format!("Publish for {name}"),
    }
}

fn check(id: &str, tone: Tone, says: &str, button: &str) -> PublishCheck {
    PublishCheck { id: id.to_owned(), tone, says: says.to_owned(), button: button.to_owned() }
}

fn step(name: &str, state: StepState) -> PublishStep {
    PublishStep { name: name.to_owned(), state, end: String::new() }
}

struct Rig {
    form: PublishForm,
    bounds: Rect,
}

impl Rig {
    fn new() -> Self {
        let mut form = PublishForm::new();
        form.set_project("Harbour", "1.2");
        form.set_places(vec![place("windows", "Windows", false), place("browser", "Browser", false), place("mac", "macOS", true)]);
        form.set_folder("C:/work/harbour/build");
        form.set_choices(vec![PublishChoice {
            id: "scripts".to_owned(),
            name: "Scripts".to_owned(),
            names: ["Machine Code", "Interpreted"].map(str::to_owned).to_vec(),
            chosen: 0,
            says: "Runs fastest".to_owned(),
        }]);
        let part = |name: &str, bytes, family| PackagePart { name: name.to_owned(), bytes, says: format!("{bytes} B"), family };
        form.set_package(Package::Is {
            says: "96 MB, 41 files".to_owned(),
            parts: vec![part("Program", 60_000_000, Family::Script), part("Models", 30_000_000, Family::Model), part("Sounds", 1, Family::Sound)],
        });
        form.set_checks(vec![
            check("starts", Tone::Success, "It begins with the scene Main.", ""),
            check("light", Tone::Warning, "The light of 3 scenes has changed since it was baked, so those scenes look older than they are in Hex.", "Bake Now"),
            check("speed", Tone::Neutral, "Nobody measured how fast it runs.", "Measure"),
        ]);
        form.set_hint("Took 18 s last time");
        let mut rig = Self { form, bounds: USUAL };
        rig.tick();
        rig
    }

    fn context(&self) -> EventCtx {
        EventCtx::new(self.bounds, self.bounds, true, true, false, true, Font::ui())
    }

    fn send(&mut self, event: InputEvent, held: Modifiers, mouse: Vec2) {
        let mut ctx = self.context();
        self.form.event(&mut ctx, &Event { time: 0.0, event, modifiers: held, mouse });
        self.tick();
    }

    fn tick(&mut self) {
        let mut ctx = self.context();
        self.form.tick(&mut ctx, 1.0 / 60.0);
    }

    fn keys(&mut self, keys: &[Key]) {
        for key in keys {
            self.send(InputEvent::key(*key, true), Modifiers::default(), Vec2::ZERO);
            self.send(InputEvent::key(*key, false), Modifiers::default(), Vec2::ZERO);
        }
    }

    fn click(&mut self, part: Part) {
        let at = self.form.places(self.bounds).area_of(part).unwrap_or_else(|| panic!("no {part:?}")).center();
        for down in [true, false] {
            self.send(InputEvent::mouse(MouseButton::Left, down, at), Modifiers::default(), at);
        }
    }

    fn asked(&mut self) -> Vec<PublishEvent> {
        self.form.take_events()
    }
}

#[test]
fn a_package_is_made_with_the_keyboard_alone() {
    let mut rig = Rig::new();
    rig.keys(&[Key::Down]);
    assert_eq!(rig.asked(), [PublishEvent::Place("browser".to_owned())]);
    // The folder is chosen as a whole when the keyboard comes to it.
    rig.keys(&[Key::Tab]);
    rig.send(InputEvent::Text("D:/out".to_owned()), Modifiers::default(), Vec2::ZERO);
    assert_eq!(rig.form.folder(), "D:/out");
    assert_eq!(rig.asked(), [PublishEvent::Folder("D:/out".to_owned())]);
    rig.keys(&[Key::Tab, Key::Enter]);
    assert_eq!(rig.asked(), [PublishEvent::Browse]);
    rig.keys(&[Key::Tab, Key::Right, Key::Right]);
    assert_eq!(rig.asked(), [PublishEvent::Choice("scripts".to_owned(), 1)], "there are only two");
    // The next stops are the checks that somebody can do something about.
    rig.keys(&[Key::Tab, Key::Enter, Key::Tab, Key::Enter]);
    assert_eq!(rig.asked(), ["light", "speed"].map(|id| PublishEvent::Press(id.to_owned())));
    rig.keys(&[Key::Tab, Key::Tab, Key::Enter]);
    assert_eq!(rig.asked(), [PublishEvent::Publish]);
    rig.keys(&[Key::Escape]);
    assert_eq!(rig.asked(), [PublishEvent::Close]);
}

#[test]
fn enter_publishes_from_where_the_window_begins() {
    let mut rig = Rig::new();
    rig.keys(&[Key::Enter]);
    assert_eq!(rig.asked(), [PublishEvent::Publish]);
}

#[test]
fn what_can_not_be_made_here_can_be_read_and_not_begun() {
    let mut rig = Rig::new();
    rig.click(Part::Place(2));
    assert_eq!(rig.asked(), [PublishEvent::Place("mac".to_owned())]);
    assert!(!rig.form.can_publish());
    rig.keys(&[Key::Enter]);
    rig.click(Part::Publish);
    assert!(rig.asked().is_empty());
    assert!(!rig.form.stops().contains(&Part::Publish));
    // The places come again when a tool was found, and what was chosen stays.
    rig.form.set_places(vec![place("mac", "macOS", false), place("windows", "Windows", false)]);
    assert_eq!(rig.form.chosen_place().map(|place| place.id.as_str()), Some("mac"));
    rig.keys(&[Key::Enter]);
    assert_eq!(rig.asked(), [PublishEvent::Publish]);
    rig.form.set_folder(" ");
    assert!(!rig.form.can_publish(), "there is no folder to put it into");
}

#[test]
fn while_it_runs_only_its_button_stops_it() {
    let mut rig = Rig::new();
    rig.form.say("from the last time");
    rig.form.set_run(PublishRun::Runs);
    rig.form.set_steps(vec![step("Build", StepState::Done), step("Pack", StepState::Runs), step("Copy", StepState::Waits)]);
    assert!(rig.form.said().is_empty());
    rig.click(Part::Place(1));
    rig.click(Part::Browse);
    rig.click(Part::ChoiceName(0, 1));
    // A press that was meant for something else doesn't throw minutes of work away.
    rig.keys(&[Key::Escape]);
    assert!(rig.asked().is_empty());
    assert_eq!(rig.form.chosen_place().map(|place| place.id.as_str()), Some("windows"));
    rig.keys(&[Key::Enter]);
    assert_eq!(rig.asked(), [PublishEvent::Stop]);
    let node = rig.form.node(rig.bounds);
    let bar = node.children.iter().find(|node| node.role == Role::ProgressIndicator).expect("how far it is");
    assert_eq!((bar.value.as_str(), bar.description.as_str()), ("1 of 3 steps", "Pack"));
}

#[test]
fn what_came_out_can_be_opened_at_once() {
    let mut rig = Rig::new();
    rig.form.set_run(PublishRun::Runs);
    let buttons = [("show", "Show in Explorer"), ("play", "Play")].map(|(id, name)| PublishButton { id: id.to_owned(), name: name.to_owned() });
    rig.form.set_run(PublishRun::Done { title: "Published for Windows".to_owned(), says: "C:/work/harbour/build/windows".to_owned(), buttons: buttons.to_vec() });
    rig.keys(&[Key::Enter, Key::Tab, Key::Enter]);
    assert_eq!(rig.asked(), ["show", "play"].map(|id| PublishEvent::Press(id.to_owned())));
    assert!(rig.form.place_of("play").is_some() && rig.form.place_of("light").is_none());
    // What was made was for the place before.
    rig.click(Part::Place(1));
    assert_eq!(*rig.form.run(), PublishRun::Ready);
}

/// A click at a place that the form only gets with its first frame would go beside it.
#[test]
fn nothing_has_a_place_before_the_form_was_there_for_a_frame() {
    let mut form = PublishForm::new();
    form.set_places(vec![place("browser", "Browser", false)]);
    assert_eq!(form.place_of("browser"), None);
    let mut rig = Rig::new();
    rig.click(Part::Place(0));
    assert!(rig.form.place_of("browser").is_some_and(|at| rig.bounds.contains(at)));
}

#[test]
fn a_failure_says_what_the_tools_said_last() {
    let mut rig = Rig::new();
    rig.form.set_run(PublishRun::Runs);
    for at in 0..MOST_LINES + 5 {
        rig.form.say(format!("line {at}"));
    }
    rig.form.set_run(PublishRun::Failed { title: "The package wasn't made".to_owned(), says: "The disk is full.".to_owned() });
    assert_eq!((rig.form.said().len(), rig.form.said()[0].as_str()), (MOST_LINES, "line 5"));
    let node = rig.form.node(rig.bounds);
    assert!(node.children.iter().any(|node| node.role == Role::Alert && node.name == "The package wasn't made"));
    rig.keys(&[Key::Enter]);
    assert_eq!(rig.asked(), [PublishEvent::Publish], "Enter tries it again");
}

/// Every part is in the window and none lies over another one, also in the smallest window.
#[test]
fn nothing_lies_over_anything_else() {
    let done = PublishRun::Done {
        title: "Published for the browser".to_owned(),
        says: "C:/a/long/way/to/a/project/that/somebody/keeps/deep/in/their/folders/harbour/build/browser/harbour-1.2-release".to_owned(),
        buttons: ["Show in Explorer", "Play in the Browser"].map(|name| PublishButton { id: name.to_owned(), name: name.to_owned() }).to_vec(),
    };
    for bounds in [USUAL, LEAST] {
        for run in [PublishRun::Ready, PublishRun::Runs, done.clone()] {
            let mut rig = Rig::new();
            rig.bounds = bounds;
            rig.form.set_run(run.clone());
            rig.tick();
            let places = rig.form.places(bounds);
            // Checks scroll, and the names of a choice lie on it.
            let fixed: Vec<_> = places.parts.iter().filter(|(part, _)| !matches!(part, Part::Check(_) | Part::ChoiceName(..))).collect();
            for (at, (part, area)) in fixed.iter().enumerate() {
                assert!(area.x >= bounds.x && area.right() <= bounds.right() && area.y >= bounds.y && area.bottom() <= bounds.bottom(), "{run:?}: {part:?} {area:?}");
                assert!(area.width > 20.0, "{run:?}: {part:?} {area:?}");
                for (other, there) in &fixed[at + 1..] {
                    let lies_over = area.x < there.right() && there.x < area.right() && area.y < there.bottom() && there.y < area.bottom();
                    assert!(!lies_over, "{run:?} at {}: {part:?} {area:?} and {other:?} {there:?}", bounds.width);
                }
            }
            assert!(places.list.height >= 60.0, "{run:?} at {}: {:?} is left for the list", bounds.width, places.list);
        }
    }
}

#[test]
fn it_says_what_it_is_to_somebody_who_does_not_see_it() {
    let rig = Rig::new();
    let node = rig.form.node(rig.bounds);
    assert_eq!((node.role, node.name.as_str(), node.value.as_str()), (Role::Dialog, "Publish Harbour", "1.2"));
    let of = |role: Role| node.children.iter().filter(|node| node.role == role).collect::<Vec<_>>();
    let places = of(Role::RadioButton);
    assert_eq!(places.iter().map(|node| node.is_checked).collect::<Vec<_>>(), [Some(true), Some(false), Some(false)]);
    assert_eq!(places[2].value, "needs a Mac");
    assert_eq!(of(Role::ComboBox)[0].value, "Machine Code");
    assert!(of(Role::Button).iter().all(|node| !node.name.is_empty()));
    assert_eq!(of(Role::Group)[0].children.len(), 3);
}

#[test]
fn the_folder_is_only_lit_while_it_has_the_keyboard() {
    let mut rig = Rig::new();
    let is_lit = |rig: &mut Rig| {
        (0..60).for_each(|_| rig.tick());
        rig.form.folder.ring() > 0.5
    };
    assert!(!is_lit(&mut rig), "the place has it");
    rig.click(Part::Folder);
    assert!(is_lit(&mut rig));
}

#[test]
fn a_move_of_the_mouse_is_drawn_when_something_else_is_under_it() {
    let mut rig = Rig::new();
    let area = |rig: &Rig, part: Part| rig.form.places(rig.bounds).area_of(part).expect("a place").center();
    let (one, other) = (area(&rig, Part::Place(1)), area(&rig, Part::Cancel));
    let mut is_drawn = |at: Vec2| {
        let mut ctx = rig.context();
        rig.form.event(&mut ctx, &Event { time: 0.0, event: InputEvent::moved(at), modifiers: Modifiers::default(), mouse: at });
        ctx.needs_redraw()
    };
    assert_eq!([one, one + Vec2::X, other, other + Vec2::X].map(&mut is_drawn), [true, false, true, false]);
    // The mouse leaves, and what was lit under it goes dark once.
    let mut leaves = || {
        let mut ctx = EventCtx::new(rig.bounds, rig.bounds, true, false, false, true, Font::ui());
        rig.form.tick(&mut ctx, 0.0);
        (ctx.needs_redraw(), rig.form.pointer)
    };
    assert_eq!([leaves(), leaves()], [(true, None), (false, None)]);
}
