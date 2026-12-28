//! A project is made without the mouse, the folder goes along with the name, and nothing lies over anything else.

use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton};

use super::*;
use crate::accessibility::Role;

const USUAL: Rect = Rect::new(0.0, 0.0, 1140.0, 600.0);
const LEAST: Rect = Rect::new(0.0, 0.0, 720.0, 420.0);

fn one_type(id: &str, name: &str, words: &[&str]) -> ProjectType {
    ProjectType {
        id: id.to_owned(),
        name: name.to_owned(),
        about: "What it is".to_owned(),
        says: "What somebody gets, in a sentence that is long enough to take two lines in the panel.".to_owned(),
        words: words.iter().map(|word| (*word).to_owned()).collect(),
        facts: vec![ProjectFact { name: "Start".to_owned(), keys: "F5".to_owned(), says: "builds it and stops at breakpoints".to_owned() }],
        options: vec!["git".to_owned()],
        ..ProjectType::default()
    }
}

fn language(id: &str, name: &str, types: Vec<ProjectType>) -> ProjectLanguage {
    ProjectLanguage {
        id: id.to_owned(),
        name: name.to_owned(),
        letters: id.to_owned(),
        ink: None,
        about: "What people know it for".to_owned(),
        words: Vec::new(),
        state: "1.2".to_owned(),
        tone: Tone::Neutral,
        missing: None,
        types,
    }
}

fn languages() -> Vec<ProjectLanguage> {
    let mut web = one_type("web", "Web Service", &["api", "axum"]);
    web.download = Some(ProjectDownload {
        from: "crates.io".to_owned(),
        says: "About 40 packages, 12 MB.".to_owned(),
        commands: "cargo add axum tokio".to_owned(),
        warns: "Packages can run scripts of their own while they build.".to_owned(),
    });
    web.options.push("namespace".to_owned());
    let mut go = language("go", "Go", vec![one_type("program", "Console App", &["cli"])]);
    go.missing = Some(MissingTool { title: "Go isn't installed".to_owned(), says: "The project can be made without it.".to_owned(), button: "Set Up Go...".to_owned() });
    vec![
        language("c", "C", vec![one_type("program", "Console App", &["cli"])]),
        language("cpp", "C++", vec![one_type("program", "Console App", &["cli"])]),
        go,
        language("rs", "Rust", vec![one_type("program", "Console App", &["cli"]), one_type("library", "Library", &[]), web]),
        language("ts", "TypeScript", vec![one_type("program", "Console App", &["cli", "node"])]),
    ]
}

struct Rig {
    form: ProjectForm,
    bounds: Rect,
}

impl Rig {
    fn new() -> Self {
        let mut form = ProjectForm::new(languages(), 1);
        form.set_option(ProjectOption { id: "git".to_owned(), name: "Git".to_owned(), value: OptionValue::Switch(true), short: "Git on".to_owned(), is_own: false });
        form.set_option(ProjectOption {
            id: "namespace".to_owned(),
            name: "Namespace".to_owned(),
            value: OptionValue::Text("harbour".to_owned()),
            short: String::new(),
            is_own: false,
        });
        form.set_files(["src/main", "tests/main", "README.md", ".gitignore"].map(str::to_owned).to_vec());
        form.set_has_output(true);
        form.begin("my-project", "C:/work");
        Self { form, bounds: USUAL }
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

    fn types(&mut self, text: &str) {
        for letter in text.chars() {
            self.send(InputEvent::Text(letter.to_string()), Modifiers::default(), Vec2::ZERO);
        }
    }

    fn click(&mut self, part: Part) {
        let at = self.places().area_of(part).unwrap_or_else(|| panic!("no {part:?}")).center();
        for down in [true, false] {
            self.send(InputEvent::mouse(MouseButton::Left, down, at), Modifiers::default(), at);
        }
    }

    fn places(&self) -> Places {
        self.form.places(self.bounds)
    }

    /// What it asked for, without the news that something is another one.
    fn asked(&mut self) -> Vec<ProjectFormEvent> {
        self.form.take_events().into_iter().filter(|event| *event != ProjectFormEvent::Changed).collect()
    }
}

fn path(parent: &str, name: &str) -> String {
    std::path::Path::new(parent).join(name).to_string_lossy().into_owned()
}

/// People who can't use a mouse make a project that isn't the first in any list.
#[test]
fn a_project_is_made_with_the_keyboard_alone() {
    let mut rig = Rig::new();
    rig.types("rus");
    assert_eq!(rig.form.found.len(), 1);
    rig.keys(&[Key::Enter]);
    assert_eq!(rig.form.chosen_language().map(|one| one.id.as_str()), Some("rs"));
    // What is there as a name is chosen as a whole, so whatever is typed takes its place.
    rig.types("harbour");
    assert_eq!((rig.form.name(), rig.form.folder()), ("harbour", path("C:/work", "harbour").as_str()));
    rig.keys(&[Key::Down]);
    assert_eq!(rig.form.chosen_type().map(|one| one.id.as_str()), Some("library"), "there is no other row, so the one beside it");
    rig.bounds = LEAST;
    rig.keys(&[Key::Up, Key::Down]);
    assert_eq!(rig.form.chosen_type().map(|one| one.id.as_str()), Some("web"), "the one below in a grid of two columns");
    rig.keys(&[Key::Up, Key::Enter]);
    let wanted = NewProject { language: "rs".to_owned(), project_type: "program".to_owned(), name: "harbour".to_owned(), word: "harbour".to_owned(), folder: path("C:/work", "harbour") };
    assert_eq!(rig.asked(), [ProjectFormEvent::Create(wanted)]);
}

#[test]
fn the_first_page_goes_with_the_arrows_and_back() {
    let mut rig = Rig::new();
    rig.keys(&[Key::Down]);
    assert_eq!(rig.form.at, Some(0), "nothing was lit before");
    // C stands alone under those used last, so the next one is in the first row of all.
    rig.keys(&[Key::Down, Key::Right, Key::Right]);
    assert_eq!(rig.form.at, Some(3));
    rig.keys(&[Key::Right, Key::Left, Key::Enter]);
    assert_eq!(rig.form.chosen_language().map(|one| one.id.as_str()), Some("rs"));
    rig.keys(&[Key::Escape]);
    assert!(rig.form.chosen_language().is_none());
    assert_eq!(rig.form.at, Some(3), "it stands where it was");
    rig.types("go");
    rig.keys(&[Key::Escape]);
    assert!(!rig.form.is_searching() && rig.asked().is_empty(), "the first one empties the line");
    rig.keys(&[Key::Escape]);
    assert_eq!(rig.asked(), [ProjectFormEvent::Close]);
}

#[test]
fn what_is_meant_comes_first() {
    let mut rig = Rig::new();
    let found = |rig: &Rig| rig.form.found.iter().map(|found| rig.form.id_of(*found)).collect::<Vec<_>>();
    rig.types("c");
    assert_eq!(found(&rig)[..2], [("c".to_owned(), None), ("cpp".to_owned(), None)]);
    rig.keys(&[Key::Escape]);
    // A stack is found by the name of what it uses.
    rig.types("axum");
    assert_eq!(found(&rig), [("rs".to_owned(), Some("web".to_owned()))]);
    rig.keys(&[Key::Enter]);
    assert_eq!(rig.form.chosen_type().map(|one| one.id.as_str()), Some("web"));
    rig.keys(&[Key::Escape]);
    rig.types("zzz");
    assert!(found(&rig).is_empty());
    rig.keys(&[Key::Enter]);
    assert!(rig.form.chosen_language().is_none(), "Enter does nothing where nothing was found");
}

#[test]
fn the_folder_goes_along_with_the_name_until_it_is_written() {
    let mut rig = Rig::new();
    assert!(rig.form.open_at("ts", None));
    assert!(!rig.form.open_at("cobol", None));
    rig.types("sail");
    assert_eq!(rig.form.folder(), path("C:/work", "sail"));
    rig.keys(&[Key::Tab]);
    rig.types("D:/boats");
    rig.click(Part::Name);
    rig.types("s");
    assert!(rig.form.name().contains("sail") && rig.form.folder() == "D:/boats", "{} in {}", rig.form.name(), rig.form.folder());
    rig.form.set_parent("E:/sea");
    assert_eq!(rig.form.folder(), path("E:/sea", rig.form.name()));
}

/// `Ada's Yard` for people, `AdasYard` for the disk and the code.
#[test]
fn a_name_that_is_no_word_gets_one_that_can_be_changed() {
    let mut rig = Rig::new();
    rig.form = std::mem::replace(&mut rig.form, ProjectForm::new(Vec::new(), 0)).with_words(|name| name.replace(['\'', ' '], ""));
    rig.form.open_at("ts", None);
    let name_at = rig.places().area_of(Part::Name);
    rig.types("Yard");
    assert_eq!((rig.form.word(), rig.places().area_of(Part::Word)), ("Yard", None), "the name is one itself");
    rig.types(" of Ada's");
    assert_eq!((rig.form.word(), rig.form.folder()), ("YardofAdas", path("C:/work", "YardofAdas").as_str()));
    assert!(rig.places().area_of(Part::Word).is_some());
    assert_eq!(rig.places().area_of(Part::Name), name_at, "the line that somebody types in stays where it is");
    rig.keys(&[Key::Tab]);
    rig.types("Yard1");
    rig.click(Part::Name);
    rig.types("x");
    assert_eq!((rig.form.word(), rig.form.folder()), ("Yard1", path("C:/work", "Yard1").as_str()), "it is somebody's own now");
    rig.keys(&[Key::Enter]);
    let asked = rig.asked();
    let [ProjectFormEvent::Create(wanted)] = &asked[..] else { panic!("{asked:?}") };
    assert!(wanted.word == "Yard1" && wanted.name.contains("Ada's"), "{wanted:?}");
    // Whoever takes it away has the one made from the name again.
    rig.click(Part::Word);
    rig.form.word.select_all();
    rig.keys(&[Key::Backspace, Key::Tab]);
    assert_eq!(rig.form.word(), rig.form.name().replace(['\'', ' '], ""));
}

#[test]
fn nothing_is_made_in_a_folder_that_is_taken() {
    let mut rig = Rig::new();
    rig.form.open_at("rs", None);
    rig.form.set_place(PlaceSays { says: "There are 3 files in it".to_owned(), tone: Tone::Danger, refuses: true, instead: Some(path("C:/work", "my-project-2")), ..PlaceSays::default() });
    rig.keys(&[Key::Enter]);
    rig.click(Part::Create);
    assert!(rig.asked().is_empty());
    // Name, folder, Browse, and then what it offers in place of it.
    rig.keys(&[Key::Tab, Key::Tab, Key::Tab, Key::Enter]);
    assert_eq!((rig.form.folder(), rig.form.name()), (path("C:/work", "my-project-2").as_str(), "my-project"));
    assert!(rig.form.take_events().contains(&ProjectFormEvent::Changed), "the program looks at the other folder");
    rig.form.set_place(PlaceSays::default());
    rig.keys(&[Key::Enter]);
    assert!(matches!(rig.asked()[..], [ProjectFormEvent::Create(_)]));
}

#[test]
fn a_tool_that_is_not_there_can_be_got_and_does_not_hold_it_up() {
    let mut rig = Rig::new();
    rig.form.open_at("go", None);
    rig.click(Part::GetTool);
    assert_eq!(rig.asked(), [ProjectFormEvent::GetTool("go".to_owned())]);
    rig.keys(&[Key::Enter]);
    assert!(matches!(rig.asked()[..], [ProjectFormEvent::Create(_)]));
    // The version is known a moment later. What was typed and chosen stays.
    rig.types("tide");
    let mut found = languages();
    found[2].missing = None;
    found.rotate_left(1);
    rig.form.set_languages(found, 1);
    assert_eq!((rig.form.chosen_language().map(|one| one.id.as_str()), rig.form.name()), (Some("go"), "tide"));
    assert!(rig.places().plate.is_none());
}

#[test]
fn an_option_that_somebody_set_stays() {
    let mut rig = Rig::new();
    rig.form.open_at("rs", Some("web"));
    let namespace = |text: &str| ProjectOption {
        id: "namespace".to_owned(),
        name: "Namespace".to_owned(),
        value: OptionValue::Text(text.to_owned()),
        short: String::new(),
        is_own: false,
    };
    rig.form.set_option(namespace("sail"));
    assert_eq!(rig.form.option("namespace"), Some(&OptionValue::Text("sail".to_owned())));
    rig.click(Part::More);
    rig.click(Part::Option(0));
    assert_eq!(rig.form.option("git"), Some(&OptionValue::Switch(false)));
    rig.click(Part::Option(1));
    rig.types("ing");
    let own = rig.form.option("namespace").cloned();
    assert_ne!(own, Some(OptionValue::Text("sail".to_owned())));
    rig.form.set_option(namespace("other"));
    assert_eq!(rig.form.option("namespace").cloned(), own);
    // What can't be changed counts for all, and the keyboard goes past it.
    let around = ProjectOption { id: "git".to_owned(), name: "Git".to_owned(), value: OptionValue::Says("in the repository harbour".to_owned()), short: String::new(), is_own: false };
    rig.form.set_option(around);
    assert!(matches!(rig.form.option("git"), Some(OptionValue::Says(_))));
    assert!(!rig.form.stops().contains(&Part::Option(0)) && rig.form.stops().contains(&Part::Option(1)));
    // The next project begins with what is usual again.
    rig.form.begin("next", "C:/work");
    rig.form.set_option(namespace("next"));
    assert_eq!(rig.form.option("namespace"), Some(&OptionValue::Text("next".to_owned())));
}

#[test]
fn while_it_is_made_it_can_only_be_stopped() {
    let mut rig = Rig::new();
    rig.form.open_at("rs", Some("web"));
    rig.types("quay");
    rig.form.take_events();
    rig.form.set_progress(Some(ProjectProgress { title: "Loading packages".to_owned(), says: "axum 0.9".to_owned(), share: None }));
    rig.types("x");
    rig.click(Part::Type(0));
    rig.keys(&[Key::Escape]);
    assert_eq!((rig.form.name(), rig.form.chosen_type().map(|one| one.id.as_str())), ("quay", Some("web")));
    assert!(rig.places().area_of(Part::Create).is_none() && rig.asked().is_empty());
    rig.keys(&[Key::Enter]);
    assert_eq!(rig.asked(), [ProjectFormEvent::Stop]);
    rig.form.fail("The packages didn't load", "crates.io doesn't answer");
    assert_eq!(rig.form.failure().map(|(title, _)| title), Some("The packages didn't load"));
    assert_eq!(rig.form.name(), "quay", "it stays for the next try");
    rig.keys(&[Key::Enter]);
    assert!(matches!(rig.asked()[..], [ProjectFormEvent::Create(_)]) && rig.form.failure().is_none());
}

/// Every part is in the window and none lies over another one, also in the smallest window with everything on it.
#[test]
fn nothing_lies_over_anything_else() {
    for bounds in [USUAL, LEAST] {
        for (name, set) in [
            ("plain", (|_| {}) as fn(&mut ProjectForm)),
            ("tool", |form| assert!(form.open_at("go", None))),
            ("options", |form| {
                assert!(form.open_at("rs", Some("web")));
                form.more = true;
            }),
            ("taken", |form| {
                assert!(form.open_at("rs", Some("web")));
                form.set_place(PlaceSays { says: "There are 3 files in it".to_owned(), tone: Tone::Danger, refuses: true, instead: Some("C:/work/other".to_owned()), ..PlaceSays::default() });
            }),
            ("word", |form| {
                assert!(form.open_at("rs", Some("web")));
                form.word.set_text("harbour_1");
                form.set_place(PlaceSays { says: "It can't be called so".to_owned(), tone: Tone::Danger, refuses: true, of: SaysOf::Word, instead: None });
            }),
            ("failed", |form| {
                assert!(form.open_at("rs", Some("web")));
                form.fail("It didn't work", "The disk is full");
            }),
        ] {
            let mut rig = Rig::new();
            rig.bounds = bounds;
            set(&mut rig.form);
            rig.tick();
            let places = rig.places();
            let scrolls = |part: &Part| matches!(part, Part::Row(_) | Part::Type(_));
            let fixed: Vec<_> = places.parts.iter().filter(|(part, _)| !scrolls(part) && !matches!(part, Part::OptionName(..))).collect();
            for (at, (part, area)) in fixed.iter().enumerate() {
                assert!(area.x >= bounds.x && area.right() <= bounds.right() && area.y >= bounds.y && area.bottom() <= bounds.bottom(), "{name}: {part:?} {area:?}");
                assert!(area.width > 20.0, "{name}: {part:?} {area:?}");
                for (other, there) in &fixed[at + 1..] {
                    let lies_over = area.x < there.right() && there.x < area.right() && area.y < there.bottom() && there.y < area.bottom();
                    assert!(!lies_over, "{name} at {}: {part:?} {area:?} and {other:?} {there:?}", bounds.width);
                }
            }
            assert!(places.list.height >= 46.0, "{name} at {}: {:?} is left for the list", bounds.width, places.list);
        }
    }
}

/// It is asked where its parts are several times in each frame.
#[test]
fn it_is_quick() {
    let mut rig = Rig::new();
    let mut many = languages();
    while many.len() < 40 {
        let mut more = languages();
        more.iter_mut().for_each(|one| one.id += &many.len().to_string());
        many.extend(more);
    }
    rig.form.set_languages(many, 5);
    rig.form.open_at("rs", Some("web"));
    rig.tick();
    let begin = std::time::Instant::now();
    for _ in 0..100 {
        rig.tick();
    }
    let each = begin.elapsed() / 100;
    assert!(each.as_micros() < 4000, "{each:?} for a frame, without optimization");
}

#[test]
fn both_pages_say_what_is_on_them() {
    let mut form = ProjectForm::new(languages(), 0);
    form.begin("yard", "D:/projects");
    let node = form.access_node(USUAL).expect("the languages");
    assert!(node.nameless().is_empty(), "{node:?}");
    let rust = node.find(Role::ListBoxOption, "Rust").expect("a language");
    assert_eq!((rust.value.as_str(), rust.place), ("1.2", Some((3, 5))));
    assert!(form.open_at("rs", Some("web")));
    let node = form.access_node(USUAL).expect("the types");
    assert!(node.nameless().is_empty(), "{node:?}");
    assert!(node.find(Role::ListBoxOption, "Web Service").expect("a type").is_selected);
    assert_eq!(node.find(Role::TextInput, "Name").expect("a field").value, "yard");
    assert!(!node.find(Role::Button, "Download and Create").expect("what it does").is_disabled);
}

#[test]
fn only_the_field_with_the_keyboard_is_lit() {
    let mut rig = Rig::new();
    let rings = |rig: &mut Rig| {
        (0..60).for_each(|_| rig.tick());
        [&rig.form.search, &rig.form.name, &rig.form.folder].map(|field| field.ring() > 0.5)
    };
    assert_eq!(rings(&mut rig), [true, false, false]);
    rig.keys(&[Key::Down, Key::Enter]);
    assert_eq!(rings(&mut rig)[1..], [true, false]);
    rig.click(Part::Folder);
    assert_eq!(rings(&mut rig)[1..], [false, true]);
}

#[test]
fn a_move_of_the_mouse_is_drawn_when_something_else_is_under_it() {
    let mut rig = Rig::new();
    rig.form.open_at("rs", None);
    // The line around the field comes in first.
    (0..60).for_each(|_| rig.tick());
    let area = |rig: &Rig, part: Part| rig.places().area_of(part).expect("a place").center();
    let (one, other) = (area(&rig, Part::Type(1)), area(&rig, Part::Cancel));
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
