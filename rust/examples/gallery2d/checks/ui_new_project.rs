//! The window for a new project in each of its states: the languages, what to make of one, one that is searched for, a tool that
//! isn't there, a folder that is taken, a stack with a download, how far it is and that it didn't work. The first one goes from
//! the search to the finished order with the keyboard.
use horizon::prelude::*;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::new_project::{
    MissingTool, OptionValue, PlaceSays, ProjectDownload, ProjectFact, ProjectForm, ProjectFormEvent, ProjectLanguage, ProjectOption,
    ProjectProgress, ProjectType, Thumbnail,
};
use horizon_ui::prelude::*;
use horizon_ui::theme::Tone;

use crate::GalleryScene;
use crate::harness::Script;
use crate::ui_check::{CheckState, UiCheckScene};

struct Forms {
    compositor: UiCompositor,
    module: ModuleId,
    forms: Vec<WidgetId>,
    ordered: String,
}

impl Forms {
    fn ui(&mut self) -> &mut Ui {
        &mut self.compositor.module_mut(self.module).unwrap().ui
    }

    fn form(&self) -> &ProjectForm {
        self.compositor.module(self.module).unwrap().ui.get::<ProjectForm>(self.forms[0]).expect("a form")
    }

    fn is_at(&self, of_type: &str) -> bool {
        self.form().chosen_type().is_some_and(|one| one.name == of_type)
    }

    fn take(&mut self) {
        let id = self.forms[0];
        for event in self.ui().get_mut::<ProjectForm>(id).expect("a form").take_events() {
            if let ProjectFormEvent::Create(wanted) = event {
                self.ordered = format!("{} {} in {}", wanted.language, wanted.project_type, wanted.folder);
            }
        }
    }
}

impl CheckState for Forms {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }

    fn status(&self) -> String {
        self.ordered.clone()
    }
}

fn one_type(id: &str, name: &str, about: &str, group: &str) -> ProjectType {
    ProjectType {
        id: id.to_owned(),
        name: name.to_owned(),
        about: about.to_owned(),
        says: format!("{about}, with everything it takes to start it at once."),
        group: group.to_owned(),
        facts: vec![
            ProjectFact { name: "Starts".to_owned(), keys: "F5".to_owned(), says: "builds it and runs it in the terminal".to_owned() },
            ProjectFact { name: "Tests".to_owned(), keys: String::new(), says: "One of a greeting, passes".to_owned() },
        ],
        options: vec!["namespace".to_owned(), "git".to_owned()],
        ..ProjectType::default()
    }
}

fn languages() -> Vec<ProjectLanguage> {
    let ink = |color: u32| {
        let [_, r, g, b] = color.to_be_bytes();
        Color::rgb8(r, g, b)
    };
    let language = |id: &str, name: &str, about: &str, state: &str, color: u32, types: Vec<ProjectType>| ProjectLanguage {
        id: id.to_owned(),
        name: name.to_owned(),
        letters: id.to_owned(),
        ink: Some(ink(color)),
        about: about.to_owned(),
        words: Vec::new(),
        state: state.to_owned(),
        tone: if state == "not installed" { Tone::Warning } else { Tone::Neutral },
        missing: (state == "not installed").then(|| MissingTool {
            title: format!("{name} isn't installed"),
            says: format!("The project can be made all the same. It runs as soon as {name} is there."),
            button: format!("Set Up {name}..."),
        }),
        types,
    };
    let plain = || vec![one_type("program", "Program", "Runs in the terminal", ""), one_type("library", "Library", "For other programs", "")];
    let games = [("yard", "3D Game", "A yard, a player, coins"), ("coins", "2D Game", "A hero, ground, coins"), (">_", "Console App", "Reads and writes text")];
    let games = games.map(|(shows, name, about)| ProjectType { thumbnail: Some(Thumbnail::Letters(shows.to_owned())), ..one_type(shows, name, about, "Templates") });
    let stacks = [
        ("page", "Web Page", "A page in the browser", "Templates"),
        ("program", "Node.js App", "Runs in the terminal", "Templates"),
        ("react", "React", "Pages with Vite", "Popular Stacks"),
        ("next", "Next.js", "Pages and server in one", "Popular Stacks"),
        ("vue", "Vue", "Pages with Vite", "Popular Stacks"),
        ("svelte", "SvelteKit", "Pages and server in one", "Popular Stacks"),
        ("express", "Express", "A web server", "Popular Stacks"),
    ];
    let stacks = stacks.map(|(id, name, about, group)| ProjectType {
        download: (group != "Templates").then(|| ProjectDownload {
            from: "registry.npmjs.org".to_owned(),
            says: "About 160 packages, 90 MB, with these commands".to_owned(),
            commands: format!("npm create vite@8.0.2 coin_shop -- --template {id}-ts\nnpm install"),
            warns: "While they install, packages can run scripts of their makers.".to_owned(),
        }),
        ..one_type(id, name, about, group)
    });
    vec![
        language("rs", "Rust", "Programs, libraries, workspaces", "1.92", 0xf0a070, plain()),
        language("ts", "TypeScript", "React, Next.js, Vue, 2 more", "Node 26", 0x6fb3ff, stacks.to_vec()),
        language("hor", "HIDL", "Games, apps and programs", "included with Hex", 0xb794f6, games.to_vec()),
        language("c", "C", "Programs and libraries", "clang 23", 0x7cc4ff, plain()),
        language("cpp", "C++", "Programs and libraries", "clang 23", 0x7cc4ff, plain()),
        language("go", "Go", "Programs and modules", "not installed", 0x5ad1c8, plain()),
        language("py", "Python", "Programs and packages", "3.15", 0xffd166, plain()),
    ]
}

fn form() -> ProjectForm {
    let mut form = ProjectForm::new(languages(), 2);
    let option = |id: &str, name: &str, value: OptionValue, short: &str| ProjectOption { id: id.to_owned(), name: name.to_owned(), value, short: short.to_owned(), is_own: false };
    form.set_option(option("git", "Git", OptionValue::Switch(true), "Git on"));
    form.set_option(option("namespace", "Namespace", OptionValue::Text("CoinShop".to_owned()), "namespace CoinShop"));
    form.set_files(["src/main", "src/greeting", "tests/greeting", "README.md", ".gitignore"].map(str::to_owned).to_vec());
    form.begin("coin_shop", "D:\\Code");
    form.set_place(PlaceSays { says: "is free".to_owned(), tone: Tone::Success, ..PlaceSays::default() });
    form.set_has_output(true);
    form
}

const STATES: [&str; 6] = ["languages", "stack", "taken", "missing", "underway", "failed"];

fn in_state(state: &str) -> ProjectForm {
    let mut form = form();
    match state {
        "stack" => assert!(form.open_at("ts", Some("react"))),
        "taken" => {
            // Files and code have a name of their own when the project's isn't one word.
            form = form.with_words(|name| name.chars().filter(char::is_ascii_alphanumeric).collect());
            form.begin("Ada's Yard", "D:\\Code");
            assert!(form.open_at("hor", None));
            let instead = Some("D:\\Code\\AdasYard2".to_owned());
            form.set_place(PlaceSays { says: "There are 14 files in it. Hex never writes over them.".to_owned(), tone: Tone::Danger, refuses: true, instead, ..PlaceSays::default() });
        }
        "missing" => assert!(form.open_at("go", None)),
        "underway" => {
            assert!(form.open_at("ts", Some("react")));
            form.set_progress(Some(ProjectProgress { title: "Making coin_shop".to_owned(), says: "npm install, 74 of 160 packages".to_owned(), share: Some(0.46) }));
        }
        "failed" => {
            assert!(form.open_at("ts", Some("react")));
            form.fail("registry.npmjs.org can't be reached", "Nothing was left behind in D:\\Code. Name and folder are still filled in.");
        }
        _ => {}
    }
    form
}

/// Two across and three down, each as large as the window opens.
pub fn scene() -> impl GalleryScene {
    const SIZE: Vec2 = Vec2::new(1140.0, 600.0);
    const GAP: f32 = 30.0;
    let mut compositor = UiCompositor::new();
    compositor.design_size = Some(vec2(SIZE.x * 2.0 + GAP * 3.0, 70.0 + (SIZE.y + GAP) * 3.0));
    let module = compositor.create_named("new project");
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    let forms = STATES.iter().enumerate().map(|(at, state)| {
        let id = ui.add(in_state(state));
        let place = vec2(GAP + (at % 2) as f32 * (SIZE.x + GAP), 70.0 + (at / 2) as f32 * (SIZE.y + GAP));
        ui.set_style(id, Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), position: place, size: SIZE, ..Default::default() });
        id
    });
    let forms = forms.collect();
    let state = Forms { compositor, module, forms, ordered: String::new() };

    let mut t = Script::<Forms>::new("New Project");
    t.wait();
    t.run(|s| {
        let id = s.forms[0];
        s.ui().set_focus(Some(id));
    });
    t.press(Key::Down);
    t.press(Key::Right);
    t.press(Key::Enter);
    t.check("the arrows and Enter choose a language", |s| s.is_at("Web Page"));
    t.press(Key::Down);
    t.check("the arrows go through the types while the name has the keyboard", |s| s.is_at("React"));
    t.press(Key::Escape);
    t.check("Escape goes back to the languages", |s| s.form().chosen_language().is_none());
    t.press(Key::Down);
    t.press(Key::Enter);
    t.press(Key::Enter);
    t.run(Forms::take);
    t.check("Enter orders the project", |s| !s.ordered.is_empty());
    UiCheckScene::new(state, t)
}
