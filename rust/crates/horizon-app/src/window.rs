//! What is in the window of a program: its layout, and what goes from there to the scripts and back.
use crate::asks::{self, Asks};
use crate::lent::Lent;
use crate::look::{Look, Wish};
use crate::saves::Done;
use crate::tree::{self, Call};
use hidl_runtime::vm::Status;
use hidl_runtime::{Closure, Root, TaskId};
use hidl_std::ui;
use horizon::core::{Insets, Origin};
use horizon::layout::Style;
use horizon::prelude::Rect;
use horizon_hidl::Value;
use horizon::ui::layout_script::{LayoutView, Said, TreePart};
use horizon::ui::notices::NotificationFeed;
use horizon::ui::platform::{AppearanceSubscription, DialogWakeCallback, PlatformAppearance};
use horizon::ui::skin::AssetResolver;
use horizon::ui::theme::Tone;
use horizon::ui::{Action, Button, Ui, WidgetId};
use horizon::{Frame, Scene, SceneContext, WakeHandle};
use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

/// How far a message stays away from the edges, as far as the parts of a layout do.
const MARGIN: f32 = 16.0;

/// What the window and the desk both know.
#[derive(Default)]
pub struct Shared {
    /// [`runs`](hidl_runtime::vm::Vm::runs) of the machine when the layout was drawn.
    pub drawn: Cell<Option<u64>>,
    /// The exit code that the program closes the window with.
    pub code: Cell<i64>,
    /// Wakes the window up, from any thread.
    pub wake: Arc<OnceLock<WakeHandle>>,
}

/// A call that begins as soon as the one before it goes on, which stands still in the debugger.
struct Held {
    name: String,
    function: Root<Closure>,
    args: Vec<hidl_runtime::Value>,
    button: Option<WidgetId>,
}

pub struct App {
    window: Rc<ui::Window>,
    lent: Lent,
    shared: Rc<Shared>,
    folder: PathBuf,
    ui: Ui,
    view: Option<LayoutView>,
    calls: Vec<Call>,
    /// The calls of the script that aren't through yet, or haven't been asked what became of them, and the button of each that
    /// was pressed for it.
    begun: Vec<(TaskId, Option<WidgetId>)>,
    held: VecDeque<Held>,
    frames: u32,
    look: Look,
    asks: Asks,
    /// What went wrong, in a corner of the window.
    wrong: Option<WidgetId>,
    /// What was wrong with the layout the last time, which is said once.
    fault: Option<String>,
    appearance: Option<AppearanceSubscription>,
    is_closing: bool,
}

impl App {
    pub fn new(window: Rc<ui::Window>, lent: Lent, shared: Rc<Shared>, folder: PathBuf) -> Self {
        Self {
            window,
            lent,
            shared,
            folder,
            ui: Ui::new(),
            view: None,
            calls: vec![],
            begun: vec![],
            held: VecDeque::new(),
            frames: 0,
            look: Look::default(),
            asks: Asks::default(),
            wrong: None,
            fault: None,
            appearance: None,
            is_closing: false,
        }
    }

    /// Shows the values of the program as they are now. Gives whether there was something new.
    fn follow(&mut self) -> bool {
        let layout = self.window.layout.handle();
        let shared = self.shared.clone();
        let drawn = self.lent.with(|vm| {
            if shared.drawn.get() == Some(vm.runs()) || vm.status() == Status::Paused {
                return None;
            }
            // Nothing in a layout can wait, not even for somebody who debugs it.
            let drawn = vm.debug_unseen(|vm| {
                let drawn = ui::draw(vm, layout, &[]);
                drawn.map_err(|trap| {
                    let why = hidl_cli::fault_text(vm).unwrap_or_else(|| match trap {
                        hidl_runtime::Trap::Suspended(_) => "Layouts can't wait. Call an `async func` from an event".into(),
                        trap => trap.to_string(),
                    });
                    vm.forget_fault();
                    why
                })
            });
            // Drawing is a call as well.
            shared.drawn.set(Some(vm.runs()));
            Some(drawn)
        });
        let Some(drawn) = drawn else { return false };
        let shown = drawn.and_then(tree::ready).and_then(|ready| {
            let wish = Wish::read(&ready.theme);
            if wish != self.look.wish {
                self.look.wish = wish;
                self.look.dress(&mut self.ui);
            }
            match &mut self.view {
                Some(view) => view.update(&mut self.ui, ready.tree)?,
                None => self.view = Some(LayoutView::build(&mut self.ui, ready.tree, Some(Rc::new(Folder(self.folder.clone()))))?),
            }
            self.calls = ready.calls;
            Ok(())
        });
        match shown {
            Ok(()) => self.fault = None,
            Err(why) if self.fault.as_ref() != Some(&why) => {
                self.tell(&why);
                self.fault = Some(why);
            }
            Err(_) => {}
        }
        true
    }

    /// Forgets the functions of the scripts, before others take their place. The layout is drawn again then and has the new ones.
    pub fn let_go(&mut self) {
        self.calls.clear();
        self.shared.drawn.set(None);
    }

    /// Says how it went with what was saved.
    pub fn reloaded(&mut self, done: Done) {
        match done {
            Done::Taken(missed) => {
                self.forget_what_was_wrong();
                eprintln!("Reloaded");
                missed.iter().for_each(|why| eprintln!("{why}"));
            }
            Done::Refused(why) => self.tell(&format!("Not reloaded\n{why}")),
        }
    }

    fn forget_what_was_wrong(&mut self) {
        self.fault = None;
        if let Some(feed) = self.wrong.take() {
            self.ui.remove(feed);
        }
    }

    /// How many frames there were.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Whether something still moves, or is to be drawn.
    pub fn is_busy(&self) -> bool {
        self.ui.needs_redraw()
    }

    /// Closes the window as the x in its corner does.
    pub fn close(&mut self) {
        self.is_closing = true;
    }

    /// What is in the window, a part on a line: how deep it is, what it is, its name, what it shows and where it is.
    pub fn parts(&self) -> String {
        let mut all = String::new();
        if let Some(view) = &self.view {
            self.list(view, &view.tree().root, 0, &mut all);
        }
        all
    }

    fn list(&self, view: &LayoutView, part: &TreePart, depth: usize, all: &mut String) {
        let widget = view.places().iter().find(|(place, _)| *place == part.at).map(|(_, widget)| *widget);
        let _ = write!(all, "{:1$}{2}", "", depth * 2, part.kind);
        if let Some(name) = &part.name {
            let _ = write!(all, " {name}");
        }
        for name in ["label", "title", "text", "placeholder", "value", "index", "selected", "state", "error", "enabled"] {
            match part.property(name) {
                Some(Value::String(text)) => drop(write!(all, " {name}={text:?}")),
                Some(Value::Bool(is)) => drop(write!(all, " {name}={is}")),
                Some(Value::Number(number)) => drop(write!(all, " {name}={number}")),
                _ => {}
            }
        }
        if let Some(place) = widget.and_then(|widget| self.ui.bounds(widget)) {
            let _ = write!(all, " at {:.0},{:.0} {:.0}x{:.0}", place.x, place.y, place.width, place.height);
        }
        all.push('\n');
        for child in &part.children {
            self.list(view, child, depth + 1, all);
        }
    }

    /// Calls the scripts for what somebody has done to a part of the layout. False if the layout wants nothing done for it.
    fn answer(&mut self, widget: WidgetId, action: &Action) -> bool {
        self.hear();
        let Some(view) = &mut self.view else { return false };
        let said = view.said(&self.ui, widget, action);
        let is_meant = !said.is_empty();
        // A button whose function still waits, for an answer or a download, takes no press.
        let button = self.ui.get::<Button>(widget).map(|_| widget);
        let mut wrong = vec![];
        for said in said {
            if button.is_some() && self.begun.iter().any(|(_, of)| *of == button) {
                continue;
            }
            for call in said.name.split(',').filter_map(|call| self.calls.get(call.parse::<usize>().ok()?)) {
                if let (Some(property), Some(value)) = (&call.property, call.noted(&said)) {
                    view.note(widget, property, value);
                }
                let args = call.args(&said);
                let (name, function) = (name(&said, call), call.function.handle());
                if !self.held.is_empty() || self.lent.with(|vm| vm.status() == Status::Paused) {
                    self.held.push_back(Held { name: name.to_owned(), function: call.function.clone(), args, button });
                    continue;
                }
                match self.lent.with(|vm| hidl_cli::begin(vm, name, function, &args)) {
                    Ok(task) => self.begun.push((task, button)),
                    Err(why) => wrong.push(why),
                }
            }
        }
        wrong.iter().for_each(|why| self.tell(why));
        is_meant
    }

    /// Calls what had to wait for a call that stood still in the debugger.
    fn go_on(&mut self) {
        while !self.held.is_empty() && self.lent.with(|vm| vm.status() == Status::Ready) {
            let Some(Held { name, function, args, button }) = self.held.pop_front() else { return };
            match self.lent.with(|vm| hidl_cli::begin(vm, &name, function.handle(), &args)) {
                Ok(task) => self.begun.push((task, button)),
                Err(why) => self.tell(&why),
            }
        }
    }

    /// Says what went wrong in the calls that are through.
    fn hear(&mut self) {
        let begun = &mut self.begun;
        let wrong = self.lent.with(|vm| {
            let mut wrong = vec![];
            begun.retain(|&(task, _)| match vm.take_started(task) {
                None => true,
                Some(Ok(_)) => false,
                Some(Err(why)) => {
                    vm.heard(task);
                    wrong.push(why.text);
                    false
                }
            });
            wrong
        });
        for why in wrong {
            self.tell(&why);
        }
    }

    /// Prints it for whoever makes the program, and shows it to whoever uses it, as otherwise nothing would seem to happen.
    fn tell(&mut self, why: &str) {
        eprintln!("{why}");
        let feed = match self.wrong {
            Some(feed) => feed,
            None => {
                let feed = self.ui.add(NotificationFeed::new());
                let corner = Some(Origin::BottomRight);
                self.ui.set_style(feed, Style { anchor: Origin::BottomRight, pivot: corner, margin: Insets::all(MARGIN), ..Style::default() });
                self.ui.set_z(feed, asks::ABOVE - 1);
                *self.wrong.insert(feed)
            }
        };
        if let Some(feed) = self.ui.get_mut::<NotificationFeed>(feed) {
            feed.show(without_source(why), "warning", Tone::Danger, 12.0, vec![]);
        }
    }

    fn save_bounds(c: &mut SceneContext<'_>) {
        if let Some(queue) = c.resources.get::<horizon::desktop::DesktopCommandQueue>() {
            queue.save_bounds();
        }
    }
}

/// A message without the lines of source below it. The mark under a word is only right in a font like that of a terminal.
fn without_source(why: &str) -> String {
    let is_source = |line: &str| line.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ').starts_with('|');
    why.lines().filter(|line| !is_source(line)).collect::<Vec<_>>().join("\n")
}

/// What a call is named by where it fails.
fn name<'a>(said: &'a Said, call: &'a Call) -> &'a str {
    call.property.as_deref().unwrap_or(match said.value {
        Some(_) => "changed",
        None => "pressed",
    })
}

impl Scene for App {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        if !PlatformAppearance::is_supported() {
            PlatformAppearance::register_system();
        }
        // Somebody may switch the computer to dark while the window rests.
        let wake = c.resources.get::<WakeHandle>().cloned();
        if let Some(wake) = &wake {
            let _ = self.shared.wake.set(wake.clone());
        }
        self.appearance = Some(PlatformAppearance::subscribe(move |_| {
            if let Some(wake) = &wake {
                wake.wake();
            }
        }));
        self.look.dress(&mut self.ui);
        self.follow();
    }

    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        self.frames = self.frames.wrapping_add(1);
        PlatformAppearance::poll();
        self.look.dress(&mut self.ui);
        self.go_on();
        self.follow();
        c.update_ui_made_for(&mut self.ui, self.view.as_ref().and_then(|view| view.tree().design), dt);
        self.asks.note_focus(&self.ui);
        let actions: Vec<_> = self.ui.drain_actions().collect();
        for (widget, action) in actions {
            if !self.answer(widget, &action) && !self.asks.has(widget) && Some(widget) != self.wrong {
                let _ = c.apply_ui_action(&action);
            }
        }
        self.hear();
        while let Some(question) = ui::asked() {
            self.asks.add(question);
        }
        let wake = c.resources.get::<WakeHandle>().cloned().map(|wake| Arc::new(move || wake.wake()) as DialogWakeCallback);
        // What the scripts have changed is laid out with the next frame.
        if self.follow() | self.asks.follow(&mut self.ui, wake) {
            c.request_redraw();
        }
        if let Some(code) = ui::closing(self.window.world) {
            self.shared.code.set(code);
            self.is_closing = true;
        }
        if self.is_closing {
            Self::save_bounds(c);
            c.exit();
        }
    }

    fn draw(&mut self, _: &mut SceneContext<'_>, frame: &mut Frame) {
        frame.clear_color = self.ui.theme.background;
        frame.draw_ui_made_for(&mut self.ui, self.view.as_ref().and_then(|view| view.tree().design));
    }

    fn part_of_a_layout(&self, _: Rect, says: &str) -> Option<Rect> {
        self.ui.bounds(self.view.as_ref()?.find(says)?)
    }

    fn close_requested(&mut self, c: &mut SceneContext<'_>) -> bool {
        Self::save_bounds(c);
        true
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.asks.end();
    }
}

/// The files that a layout names, beside the program.
struct Folder(PathBuf);

impl AssetResolver for Folder {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(self.0.join(path)).ok()
    }

    fn root(&self) -> Option<&std::path::Path> {
        Some(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hidl_runtime::vm::Vm;
    use std::cell::RefCell;
    use std::time::Duration;

    const PROJECT: &str = "project { name: \"Fails\", namespace: Fails, version: 1.0.0, entry: Fails.main, typing: checked, }";
    const SCRIPT: &str = "namespace Fails;

class App {
public:
    var tries: int = 0;
    func fail() {
        this.tries += 1;
        let none: list<int> = [];
        println($\"{none[this.tries]}\");
    }
}

func main(): int {
    let app = App();
    ui.run(app, layouts.main, title: \"Fails\");
    app.tries
}
";
    const LAYOUT: &str = "layout for App
stack main {
    button fail { label: \"Fail\", on_pressed: fail() },
}
";

    /// Presses a button once in each round and closes the window then.
    struct Presses {
        app: Option<App>,
        lent: Lent,
        left: usize,
        shown: Rc<RefCell<Vec<String>>>,
    }

    impl ui::Host for Presses {
        fn rest(&mut self, vm: &mut Vm, _: Duration) {
            if let Some(window) = ui::wanted() {
                self.app = Some(App::new(Rc::new(window), self.lent.clone(), Rc::default(), PathBuf::new()));
            }
            let (Some(app), left, shown) = (&mut self.app, &mut self.left, &self.shown) else { return };
            self.lent.during(vm, || {
                app.follow();
                app.hear();
                if *left == 0 {
                    let feed = app.wrong.and_then(|feed| app.ui.get::<NotificationFeed>(feed));
                    *shown.borrow_mut() = feed.map_or(vec![], |feed| feed.cards().iter().map(|card| format!("{:?}", card.words)).collect());
                    app.window.close(0);
                    return;
                }
                *left -= 1;
                let button = app.view.as_ref().and_then(|view| view.find("fail")).expect("the button is there");
                assert!(app.answer(button, &Action::Pressed));
            });
        }
    }

    #[test]
    fn a_button_takes_a_press_after_its_function_has_failed() {
        let folder = std::env::temp_dir().join(format!("hidl fails {}", std::process::id()));
        for (file, text) in [("project.hor", PROJECT), ("scripts/Main.hor", SCRIPT), ("layouts/main.layout.hor", LAYOUT)] {
            std::fs::create_dir_all(folder.join(file).parent().unwrap()).unwrap();
            std::fs::write(folder.join(file), text).unwrap();
        }
        let shown = Rc::new(RefCell::new(vec![]));
        let host = Presses { app: None, lent: Lent::new().unwrap(), left: 3, shown: shown.clone() };
        ui::set_host(Some(Box::new(host)));
        let code = hidl_cli::run_cli_args(["run".into(), folder.as_os_str().to_owned()]);
        ui::set_host(None);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(code, 3, "the function was called once for each press");
        let shown = shown.take();
        assert_eq!(shown.len(), 3, "{shown:?}");
        assert!(shown.iter().all(|card| card.contains("V003") && !card.contains('^')), "{shown:?}");
    }

    #[test]
    fn a_message_in_the_window_has_no_lines_of_source() {
        let why = "Not reloaded\nscripts/Main.hor:43:22: error[T010]: Expected text, found int.\n43 |     this.query = 3;\n   |                  ^";
        assert_eq!(without_source(why), "Not reloaded\nscripts/Main.hor:43:22: error[T010]: Expected text, found int.");
    }
}
