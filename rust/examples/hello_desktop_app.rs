//! Native capture accepts `--quit-after <seconds>` through the shared application schedule.
//! Hello Horizon.UI: the Rust port of `samples/HelloDesktopApp`.
//!
//! A small event driven desktop application. It loads the sample's own HIDL
//! layout, wires its named controls, takes tasks from a text box, runs
//! "background jobs" off the UI thread and sleeps until something happens.
//!
//! * Native: a job is a worker thread. It queues its result and wakes the
//!   sleeping event loop through the engine's `WakeHandle`.
//! * Web: there are no threads, a job is a browser timer which queues its result
//!   and wakes the loop the same way.
//!
//! Neither touches the UI. The scene drains the queue on its own update.
#[cfg(not(target_arch = "wasm32"))]
#[path = "desktop_support/trace.rs"]
mod desktop_trace;

use horizon::prelude::*;
use horizon::ui::skin::SkinPack;
use horizon::ui::{
    Action, Ui, WidgetId,
    choices::ListBox,
    commands::{CommandRegistry, KeyUse, MenuBarModel},
    controls::{Label, TextBox},
    dialogs::{Dialog, DialogOutcome},
    menus::MenuBar,
    panels::{StatusBar, window_action},
    platform::{AppearanceSubscription, PlatformAppearance},
};
use horizon::{SceneCommands, WakeHandle};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// The C# sample's layout, byte for byte.
const LAYOUT: &str = include_str!("../../samples/HelloDesktopApp/Assets/notes.layout.hor");
const FLAT_SKIN: &str = include_str!("../../Horizon/Assets/uix/flat/skin.hor");
/// How long the sample's background job takes.
const JOB_DELAY: Duration = Duration::from_millis(600);

#[cfg(not(target_arch = "wasm32"))]
type Waker = Arc<dyn Fn() + Send + Sync>;
#[cfg(target_arch = "wasm32")]
type Waker = std::rc::Rc<dyn Fn()>;

/// A waker that asks the event loop for another frame.
#[cfg(not(target_arch = "wasm32"))]
fn waker_for(handle: WakeHandle) -> Waker {
    // The proxy is `Send`, a mutex makes sharing it between jobs sound too.
    let handle = Mutex::new(handle);
    Arc::new(move || {
        if let Ok(handle) = handle.lock() {
            handle.wake();
        }
    })
}
#[cfg(target_arch = "wasm32")]
fn waker_for(handle: WakeHandle) -> Waker {
    std::rc::Rc::new(move || handle.wake())
}

/// Run `job` once after `delay` without blocking the caller.
#[cfg(not(target_arch = "wasm32"))]
fn run_after(delay: Duration, job: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        job();
    });
}
#[cfg(target_arch = "wasm32")]
fn run_after(delay: Duration, job: impl FnOnce() + 'static) {
    use wasm_bindgen::JsCast;
    let Some(window) = web_sys::window() else {
        // No window, nothing can be waited on. Finish at once, never lose the job.
        return job();
    };
    let callback = wasm_bindgen::closure::Closure::once_into_js(job);
    let millis = delay.as_millis().min(i32::MAX as u128) as i32;
    if let Err(error) = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), millis)
    {
        web_sys::console::error_1(&error);
    }
}

/// `HH:MM:SS` of the current time of day, in UTC. The browser and the desktop
/// agree on it, local time would need a time zone database.
fn clock() -> String {
    let seconds = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
        % 86_400;
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// Results posted by background jobs, read by the scene.
#[derive(Clone, Default)]
struct Completions(Arc<Mutex<VecDeque<String>>>);
impl Completions {
    fn push(&self, result: String) {
        if let Ok(mut queue) = self.0.lock() {
            queue.push_back(result);
        }
    }
    fn drain(&self) -> Vec<String> {
        self.0
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
    }
}

/// Starts background jobs and collects what they produced.
struct Jobs {
    done: Completions,
    started: u32,
    delay: Duration,
    waker: Option<Waker>,
}
impl Jobs {
    fn new(delay: Duration) -> Self {
        Self {
            done: Completions::default(),
            started: 0,
            delay,
            waker: None,
        }
    }
    /// Start a job and return its number.
    fn start(&mut self) -> u32 {
        self.started += 1;
        let id = self.started;
        let done = self.done.clone();
        let waker = self.waker.clone();
        run_after(self.delay, move || {
            done.push(format!("Finished background job #{id} at {}", clock()));
            if let Some(wake) = waker {
                wake();
            }
        });
        id
    }
}

/// The controls the scene works with, found by the names the layout gave them.
#[derive(Clone, Copy)]
struct Controls {
    input: WidgetId,
    add: WidgetId,
    sync: WidgetId,
    tasks: WidgetId,
    menu: WidgetId,
    status: WidgetId,
}
impl Controls {
    fn find(ui: &Ui) -> Self {
        let named = |name: &str| {
            ui.find(name)
                .unwrap_or_else(|| panic!("notes.layout.hor has no control named `{name}`"))
        };
        Self {
            input: named("input"),
            add: named("add_btn"),
            sync: named("sync_btn"),
            tasks: named("tasks"),
            menu: named("menu"),
            status: named("status"),
        }
    }
}

/// Indexes of the two status bar items.
#[derive(Clone, Copy, Default)]
struct StatusItems {
    state: usize,
    count: usize,
}

#[path = "hello_desktop_app/tasks.rs"]
mod tasks;
use tasks::{decode_tasks, encode_tasks};

pub struct NotesScene {
    task_store: tasks::TaskStore,
    ui: Ui,
    controls: Option<Controls>,
    status: StatusItems,
    items: Vec<String>,
    jobs: Jobs,
    commands: CommandRegistry,
    clear_command: u64,
    quit_command: u64,
    save_command: u64,
    restore_command: u64,
    dialog: Option<(WidgetId, Option<Vec<String>>)>,
    appearance_dirty: Arc<AtomicBool>,
    _appearance_sub: Option<AppearanceSubscription>,
}

impl Default for NotesScene {
    fn default() -> Self {
        Self::new()
    }
}

impl NotesScene {
    pub fn new() -> Self {
        let mut commands = CommandRegistry::new();
        commands.declare_menu("File", &["tasks", "app"]);
        // MenuBar routes bound shortcuts globally without duplicating key handlers in the scene.
        let clear_command = commands
            .add_command(
                "File/tasks",
                "Clear tasks",
                "Ctrl+Shift+Delete",
                "",
                KeyUse::BoundWhileTyping,
                false,
            )
            .expect("the File menu has a tasks group");
        let save_command = commands
            .add_command(
                "File/tasks",
                "Save tasks",
                "Ctrl+S",
                "",
                KeyUse::BoundWhileTyping,
                false,
            )
            .expect("File/tasks");
        let restore_command = commands
            .add_command(
                "File/tasks",
                "Restore tasks",
                "Ctrl+O",
                "",
                KeyUse::BoundWhileTyping,
                false,
            )
            .expect("File/tasks");
        let quit_command = commands
            .add_command(
                "File/app",
                "Quit",
                "Alt+F4",
                "",
                KeyUse::BoundWhileTyping,
                false,
            )
            .expect("the File menu has an app group");
        Self {
            task_store: tasks::TaskStore::default(),
            ui: Ui::new(),
            controls: None,
            status: StatusItems::default(),
            items: Vec::new(),
            jobs: Jobs::new(JOB_DELAY),
            commands,
            clear_command,
            quit_command,
            save_command,
            restore_command,
            dialog: None,
            appearance_dirty: Arc::new(AtomicBool::new(false)),
            _appearance_sub: None,
        }
    }

    /// Make background jobs take `delay`.
    #[cfg(test)]
    fn with_job_delay(mut self, delay: Duration) -> Self {
        self.jobs.delay = delay;
        self
    }

    /// Wake through `waker` when a job is done, instead of the window's handle.
    #[cfg(test)]
    fn with_waker(mut self, waker: Waker) -> Self {
        self.jobs.waker = Some(waker);
        self
    }

    #[cfg(test)]
    fn tasks(&self) -> &[String] {
        &self.items
    }

    fn controls(&self) -> Controls {
        self.controls
            .expect("the scene is initialized before it is used")
    }

    /// The menu bar's content. "Clear tasks" is only enabled while there is a task.
    fn menu_model(&self) -> MenuBarModel {
        let clear = self.clear_command;
        let has_tasks = !self.items.is_empty();
        self.commands
            .build_menu_bar(|id| id != clear || has_tasks, |_| false, |_| true)
    }

    fn refresh_menu(&mut self) {
        let Some(file) = self.menu_model().menus.into_iter().next() else {
            return;
        };
        let menu = self.controls().menu;
        if let Some(bar) = self.ui.get_mut::<MenuBar>(menu) {
            match bar.menu_mut(0) {
                Some(shown) => *shown = file,
                None => bar.add_menu(file),
            }
        }
    }

    fn set_state(&mut self, text: impl Into<String>) {
        let (status, item) = (self.controls().status, self.status.state);
        if let Some(bar) = self.ui.get_mut::<StatusBar>(status) {
            bar.set_text(item, text);
        }
    }

    /// Show the list and the count of what the scene holds.
    fn refresh_list(&mut self) {
        let controls = self.controls();
        if let Some(list) = self.ui.get_mut::<ListBox<String>>(controls.tasks) {
            let prev = list.selected_indices().first().copied();
            list.set_items(self.items.clone());
            if !self.items.is_empty() {
                if let Some(idx) = prev {
                    list.select_visible_row(idx.min(self.items.len() - 1), Default::default());
                }
            }
        }
        let count = match self.items.len() {
            1 => "1 task".to_owned(),
            n => format!("{n} tasks"),
        };
        let item = self.status.count;
        if let Some(bar) = self.ui.get_mut::<StatusBar>(controls.status) {
            bar.set_text(item, count);
        }
        self.refresh_menu();
    }

    fn add_current_input(&mut self) {
        let input = self.controls().input;
        let Some(text) = self
            .ui
            .get::<TextBox>(input)
            .map(|input| input.text().trim().to_owned())
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        self.items.push(text);
        if let Some(input) = self.ui.get_mut::<TextBox>(input) {
            input.set_text("");
        }
        self.refresh_list();
        self.set_state("Task added");
    }

    fn clear_tasks(&mut self) {
        if self.items.is_empty() {
            return;
        }
        self.items.clear();
        self.refresh_list();
        self.set_state("Cleared");
    }

    fn start_background_job(&mut self) {
        let id = self.jobs.start();
        self.set_state(format!("Running job #{id}..."));
    }

    /// Take in what finished since the last update.
    fn collect_jobs(&mut self) -> bool {
        let finished = self.jobs.done.drain();
        if finished.is_empty() {
            return false;
        }
        self.items.extend(finished);
        self.refresh_list();
        self.set_state("Background job completed");
        true
    }

    fn task_dialog(&mut self, restore: bool) {
        if self.dialog.is_some() {
            return;
        }
        let result = (|| -> Result<_, String> {
            if restore {
                let text = self.task_store.load()?;
                let items = decode_tasks(&text)?;
                Ok((
                    Dialog::danger_confirm(
                        "Restore tasks?",
                        format!("Replace the current list with {} saved tasks?", items.len()),
                        "Restore",
                        "Cancel",
                    ),
                    Some(items),
                ))
            } else {
                self.task_store.save(&encode_tasks(&self.items))?;
                Ok((
                    Dialog::info("Saved tasks", format!("Saved {} tasks.", self.items.len())),
                    None,
                ))
            }
        })();
        let (dialog, items) =
            result.unwrap_or_else(|e| (Dialog::info("Task storage error", e), None));
        let id = self.ui.add(dialog);
        self.ui.set_style(
            id,
            horizon::layout::Style {
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                size: vec2(400., 200.),
                ..Default::default()
            },
        );
        self.ui.set_z(id, 100);
        self.ui.set_modal(id, true);
        self.ui.set_focus(Some(id));
        self.dialog = Some((id, items));
    }

    fn run_command(&mut self, command: u64, scene: &mut SceneCommands) {
        if command == self.save_command {
            self.task_dialog(false);
        } else if command == self.restore_command {
            self.task_dialog(true);
        } else if command == self.clear_command {
            self.clear_tasks();
        } else if command == self.quit_command {
            scene.exit();
        }
    }

    fn handle(&mut self, source: WidgetId, action: Action, c: &mut SceneContext<'_>) {
        let controls = self.controls();
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(action,Action::Command(id) if id==self.save_command || id==self.quit_command)
            && let Some(queue) = c.resources.get::<horizon::desktop::DesktopCommandQueue>()
        {
            queue.save_bounds();
        }
        match action {
            Action::Pressed if source == controls.add => self.add_current_input(),
            Action::Pressed if source == controls.sync => self.start_background_job(),
            Action::Submitted(_) if source == controls.input => self.add_current_input(),
            Action::Command(command) => self.run_command(command, c.commands),
            Action::Custom(ref req) if req == window_action::RESTORE => {
                c.commands.set_maximized(false);
            }
            ref other => {
                let _ = c.apply_ui_action(other);
            }
        }
    }
}

impl Scene for NotesScene {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        if self.jobs.waker.is_none() {
            self.jobs.waker = c.resources.get::<WakeHandle>().cloned().map(waker_for);
        }

        #[cfg(not(test))]
        if !PlatformAppearance::is_supported() {
            PlatformAppearance::register_system();
        }
        self.ui.follow_system_appearance(true);
        PlatformAppearance::apply_to_ui(&mut self.ui);

        let dirty = Arc::clone(&self.appearance_dirty);
        #[cfg(not(target_arch = "wasm32"))]
        let wake = c.resources.get::<WakeHandle>().cloned().map(waker_for);
        self._appearance_sub = Some(PlatformAppearance::subscribe(move |_| {
            dirty.store(true, Ordering::Release);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(ref w) = wake {
                w();
            }
        }));

        // The C# sample puts `UISkins.Use("flat")` on its UI before it builds any of it, so the text sizes of the
        // layout are scales of that skin's font.
        self.ui.set_skin(Some(
            SkinPack::from_hidl(FLAT_SKIN).unwrap_or_else(|error| panic!("flat skin: {error}")),
        ));
        self.ui
            .load_layout(LAYOUT)
            .unwrap_or_else(|error| panic!("notes.layout.hor does not load: {error}"));
        let controls = Controls::find(&self.ui);
        self.controls = Some(controls);
        // In a Rust stack, Fill::Both fills the cross axis. The list is the
        // flexible child between fixed-height heading, entry and status bars.
        let tasks = self.ui.style_mut(controls.tasks).expect("tasks list style");
        tasks.grow = 1.;
        tasks.shrink = 1.;
        // Keep both actions reachable when the row is narrower than its
        // preferred width. Only the editable text area gives up space.
        self.ui
            .style_mut(controls.input)
            .expect("input style")
            .shrink = 1.;

        if let Some(bar) = self.ui.get_mut::<MenuBar>(controls.menu) {
            *bar.shortcuts_mut() = self.commands.shortcuts().clone();
        }

        // Match the C# sample: center the Tasks heading and select the first row initially.
        if let Some(heading_id) = self.ui.find("heading") {
            if let Some(label) = self.ui.get_mut::<Label>(heading_id) {
                label.align = Origin::Top;
            } else if let Some(styled) = self
                .ui
                .get_mut::<horizon::ui::layout_script::LayoutStyled<Label>>(heading_id)
            {
                styled.inner.align = Origin::Top;
            }
        }
        // The tasks the layout starts with.
        if let Some(list) = self.ui.get_mut::<ListBox<String>>(controls.tasks) {
            self.items = list.items().to_vec();
            if list.visible_len() > 0 {
                list.select_visible_row(0, Default::default());
            }
        }
        // The bottom status bar: the state on the left, the count on the right.
        if let Some(bar) = self.ui.get_mut::<StatusBar>(controls.status) {
            self.status = StatusItems {
                state: bar.add("Ready", false),
                count: bar.add(format!("{} tasks", self.items.len()), true),
            };
        }
        self.refresh_menu();
    }

    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        if PlatformAppearance::poll() || self.appearance_dirty.swap(false, Ordering::AcqRel) {
            PlatformAppearance::apply_to_ui(&mut self.ui);
            c.request_redraw();
        }
        c.update_ui(&mut self.ui, dt);
        let actions: Vec<_> = self.ui.drain_actions().collect();
        #[cfg(not(target_arch = "wasm32"))]
        desktop_trace::report(&self.ui, c.input, &actions);
        for (source, action) in actions {
            self.handle(source, action, c);
        }
        if let Some((id, _)) = &self.dialog
            && let Some(outcome) = self
                .ui
                .get::<Dialog>(*id)
                .and_then(Dialog::outcome)
                .cloned()
        {
            let (id, items) = self.dialog.take().unwrap();
            self.ui.set_modal(id, false);
            self.ui.remove(id);
            if matches!(outcome, DialogOutcome::Choice { index: 0, .. })
                && let Some(items) = items
            {
                self.items = items;
                self.refresh_list();
                self.set_state("Restored");
            }
            self.ui.set_focus(Some(self.controls().input));
        }
        // A worker posted a result and woke us: show it.
        if self.collect_jobs() {
            c.request_redraw();
        }
    }

    fn close_requested(&mut self, c: &mut SceneContext<'_>) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(queue) = c.resources.get::<horizon::desktop::DesktopCommandQueue>() {
            queue.save_bounds();
        }
        let _ = c;
        true
    }
    fn draw(&mut self, _c: &mut SceneContext<'_>, f: &mut Frame) {
        // Browser system appearance may choose dark text on a light surface.
        #[cfg(target_arch = "wasm32")]
        {
            f.clear_color = self.ui.theme.background;
        }
        f.draw_ui(&mut self.ui);
    }
}

fn config() -> EngineConfig {
    // Only redraw on input, a window event, an animation or a wake up.
    let mut config = EngineConfig::new("Hello Horizon.UI", 960, 640).application();
    // The layout draws its own title bar.
    config.window.decorations = false;
    config.clear_color = Color::rgba(0.11, 0.12, 0.15, 1.0);
    #[cfg(target_arch = "wasm32")]
    {
        config.window.canvas_id = Some("horizon-canvas".to_owned());
    }
    config
}

fn main() -> Result<(), horizon::RunError> {
    #[cfg(not(target_arch = "wasm32"))]
    let engine = {
        let capture = horizon::CaptureOptions::from_env().with_args(std::env::args().skip(1));
        GameEngine::new(config()).with_capture(capture)
    };
    #[cfg(target_arch = "wasm32")]
    let engine = GameEngine::new(config());
    #[cfg(not(target_arch = "wasm32"))]
    let engine = {
        let mut engine = engine;
        engine.desktop.persist_bounds = Some("HelloDesktopApp".into());
        engine
    };
    engine.run(NotesScene::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    struct App {
        engine: GameEngine,
        wakes: Arc<AtomicUsize>,
    }

    fn app_with(delay: Duration) -> App {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        let waker: Waker = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let mut engine = GameEngine::new(config());
        engine.resize([960, 640], 1.);
        engine.start(NotesScene::new().with_job_delay(delay).with_waker(waker));
        engine.tick(0.016);
        App { engine, wakes }
    }
    fn app() -> App {
        app_with(Duration::from_millis(5))
    }

    impl App {
        fn scene(&self) -> &NotesScene {
            self.engine.scenes.active::<NotesScene>().unwrap()
        }
        fn tick(&mut self) {
            self.engine.tick(0.016);
        }
        fn bounds(&self, id: WidgetId) -> Rect {
            self.scene().ui.bounds(id).expect("laid out")
        }
        fn center(&self, id: WidgetId) -> Vec2 {
            self.bounds(id).center()
        }
        fn click(&mut self, at: Vec2) {
            self.engine.push_input(InputEvent::moved(at));
            self.tick();
            self.engine
                .push_input(InputEvent::mouse(MouseButton::Left, true, at));
            self.tick();
            self.engine
                .push_input(InputEvent::mouse(MouseButton::Left, false, at));
            self.tick();
        }
        fn click_on(&mut self, id: WidgetId) {
            let at = self.center(id);
            self.click(at);
        }
        fn type_text(&mut self, text: &str) {
            self.engine.push_input(InputEvent::Text(text.into()));
            self.tick();
        }
        fn tap(&mut self, key: Key) {
            self.engine.push_input(InputEvent::key(key, true));
            self.tick();
            self.engine.push_input(InputEvent::key(key, false));
            self.tick();
        }
        fn chord(&mut self, held: &[Key], key: Key) {
            for k in held {
                self.engine.push_input(InputEvent::key(*k, true));
            }
            self.tick();
            self.tap(key);
            for k in held {
                self.engine.push_input(InputEvent::key(*k, false));
            }
            self.tick();
        }
        fn input_text(&self) -> String {
            let input = self.scene().controls().input;
            self.scene()
                .ui
                .get::<TextBox>(input)
                .unwrap()
                .text()
                .to_owned()
        }
        fn list(&self) -> Vec<String> {
            let tasks = self.scene().controls().tasks;
            self.scene()
                .ui
                .get::<ListBox<String>>(tasks)
                .unwrap()
                .items()
                .to_vec()
        }
        fn status_text(&self, item: usize) -> String {
            let status = self.scene().controls().status;
            self.scene()
                .ui
                .get::<StatusBar>(status)
                .unwrap()
                .text(item)
                .to_owned()
        }
        fn state(&self) -> String {
            self.status_text(self.scene().status.state)
        }
        fn count(&self) -> String {
            self.status_text(self.scene().status.count)
        }
        fn focus_input(&mut self) {
            let input = self.scene().controls().input;
            self.click_on(input);
        }
        /// Tick until `done`, as a real loop would while it is woken. Fails after two seconds.
        fn wait_until(&mut self, mut done: impl FnMut(&App) -> bool) {
            let start = Instant::now();
            while !done(self) {
                assert!(start.elapsed() < Duration::from_secs(2), "timed out");
                std::thread::sleep(Duration::from_millis(2));
                self.tick();
            }
        }
    }

    #[test]
    fn starts_with_the_layouts_tasks() {
        let app = app();
        let scene = app.scene();
        assert_eq!(scene.tasks().len(), 3);
        assert_eq!(scene.tasks()[0], "Try typing a new task above");
        assert_eq!(app.list(), scene.tasks());
        assert_eq!(app.state(), "Ready");
        assert_eq!(app.count(), "3 tasks");
        assert_eq!(app.input_text(), "");
    }

    #[test]
    fn the_layout_places_its_controls() {
        let app = app();
        let controls = app.scene().controls();
        let viewport = Rect::new(0., 0., 960., 640.);
        for id in [
            controls.input,
            controls.add,
            controls.sync,
            controls.tasks,
            controls.status,
        ] {
            let bounds = app.bounds(id);
            assert!(bounds.width > 0. && bounds.height > 0., "{bounds:?}");
            assert!(bounds.intersection(viewport).is_some());
        }
        // The input row: the text box, then Add, then the job button, side by side.
        let (input, add, sync) = (
            app.bounds(controls.input),
            app.bounds(controls.add),
            app.bounds(controls.sync),
        );
        assert!(input.right() <= add.x + 0.5 && add.right() <= sync.x + 0.5);
        // The list takes the room that is left, above the status bar.
        assert!(app.bounds(controls.tasks).bottom() <= app.bounds(controls.status).y + 0.5);
    }

    #[test]
    fn typing_and_enter_adds_the_trimmed_task() {
        let mut app = app();
        app.focus_input();
        app.type_text("  Buy milk  ");
        assert_eq!(app.input_text(), "  Buy milk  ");
        app.tap(Key::Enter);
        assert_eq!(app.scene().tasks().last().unwrap(), "Buy milk");
        assert_eq!(app.list().len(), 4);
        assert_eq!(app.list().last().unwrap(), "Buy milk");
        assert_eq!(app.input_text(), "");
        assert_eq!(app.state(), "Task added");
        assert_eq!(app.count(), "4 tasks");
    }

    #[test]
    fn the_add_button_adds_what_was_edited() {
        let mut app = app();
        app.focus_input();
        app.type_text("abc");
        app.tap(Key::Backspace);
        assert_eq!(app.input_text(), "ab");
        let add = app.scene().controls().add;
        app.click_on(add);
        assert_eq!(app.scene().tasks().last().unwrap(), "ab");
        assert_eq!(app.input_text(), "");
        assert_eq!(app.count(), "4 tasks");
    }

    #[test]
    fn blank_input_adds_nothing() {
        let mut app = app();
        app.focus_input();
        app.type_text("   ");
        app.tap(Key::Enter);
        let add = app.scene().controls().add;
        app.click_on(add);
        assert_eq!(app.scene().tasks().len(), 3);
        assert_eq!(app.state(), "Ready");
        // What was typed stays, as in the C# sample.
        assert_eq!(app.input_text(), "   ");
    }

    #[test]
    fn a_background_job_completes_and_wakes_the_loop() {
        let mut app = app();
        let sync = app.scene().controls().sync;
        app.click_on(sync);
        assert_eq!(app.state(), "Running job #1...");
        assert_eq!(app.scene().tasks().len(), 3);

        app.wait_until(|app| app.scene().tasks().len() == 4);
        let finished = app.scene().tasks().last().unwrap().clone();
        assert!(
            finished.starts_with("Finished background job #1 at "),
            "{finished}"
        );
        assert_eq!(app.list().last().unwrap(), &finished);
        assert_eq!(app.state(), "Background job completed");
        assert_eq!(app.count(), "4 tasks");
        assert_eq!(app.wakes.load(Ordering::SeqCst), 1);

        app.click_on(sync);
        assert_eq!(app.state(), "Running job #2...");
        app.wait_until(|app| app.scene().tasks().len() == 5);
        assert!(app.scene().tasks()[4].starts_with("Finished background job #2 at "));
        assert_eq!(app.wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn jobs_overlap_and_every_one_is_kept() {
        let mut app = app();
        let sync = app.scene().controls().sync;
        app.click_on(sync);
        app.click_on(sync);
        app.wait_until(|app| app.scene().tasks().len() == 5);
        let mut numbers: Vec<_> = app.scene().tasks()[3..]
            .iter()
            .map(|task| task.split_whitespace().nth(3).unwrap().to_owned())
            .collect();
        numbers.sort();
        assert_eq!(numbers, ["#1", "#2"]);
    }

    #[test]
    fn the_clear_hotkey_empties_the_list_once() {
        let mut app = app();
        assert!(clear_enabled(&app));
        app.chord(&[Key::ControlLeft, Key::ShiftLeft], Key::Delete);
        assert!(app.scene().tasks().is_empty());
        assert!(app.list().is_empty());
        assert_eq!(app.state(), "Cleared");
        assert_eq!(app.count(), "0 tasks");
        assert!(!clear_enabled(&app));

        // Nothing to clear, the state must not claim it did.
        app.focus_input();
        app.type_text("x");
        app.tap(Key::Enter);
        assert_eq!(app.count(), "1 task");
        app.chord(&[Key::ControlLeft, Key::ShiftLeft], Key::Delete);
        app.chord(&[Key::ControlLeft, Key::ShiftLeft], Key::Delete);
        assert_eq!(app.count(), "0 tasks");
    }

    #[test]
    fn delete_without_the_chord_keeps_the_tasks() {
        let mut app = app();
        app.tap(Key::Delete);
        app.chord(&[Key::ControlLeft], Key::Delete);
        assert_eq!(app.scene().tasks().len(), 3);
    }

    fn clear_enabled(app: &App) -> bool {
        let clear = app.scene().clear_command;
        app.scene()
            .menu_model()
            .menus
            .iter()
            .flat_map(|menu| &menu.items)
            .find(|item| item.id == Some(clear))
            .expect("File has Clear tasks")
            .enabled
    }

    #[test]
    fn save_shortcut_is_local_to_this_scene_fixture() {
        let mut first = app();
        let other = app();
        first.chord(&[Key::ControlLeft], Key::S);
        let encoded = first.scene().task_store.load().expect("Save tasks");
        assert_eq!(decode_tasks(&encoded).unwrap(), first.scene().tasks());
        assert!(other.scene().task_store.load().is_err());
    }

    #[test]
    fn file_popup_opens_from_the_title_bar_and_dispatches_clear_after_resize() {
        for size in [[960, 640], [720, 480]] {
            let mut app = app();
            let menu = app.scene().controls().menu;
            let open = |app: &App| app.scene().ui.get::<MenuBar>(menu).unwrap().is_open();
            assert!(!open(&app));
            app.engine.resize(size, 1.);
            app.tick();
            let point = vec2(55., 15.);
            assert_eq!(app.scene().ui.hit_test(point), Some(menu));
            app.click(point);
            assert!(open(&app));
            app.tap(Key::Escape);
            assert!(!open(&app));
            assert_eq!(app.scene().tasks().len(), 3);
            app.click(point);
            assert!(open(&app));
            let bounds = app.bounds(menu);
            let ui = &app.scene().ui;
            let popup = horizon::ui::Widget::overlay_bounds(
                ui.get::<MenuBar>(menu).unwrap(),
                bounds,
                ui.viewport(),
            )
            .expect("File must have a visible popup");
            assert!(
                popup.y >= bounds.bottom() - 0.01,
                "{popup:?} overlaps {bounds:?}"
            );
            let first_row = vec2(bounds.center().x, bounds.bottom() + 16.);
            assert_eq!(app.scene().ui.hit_test(first_row), Some(menu));
            app.click(first_row);
            assert!(!open(&app));
            assert!(app.scene().tasks().is_empty());
            assert_eq!(app.count(), "0 tasks");
        }
    }

    #[test]
    fn the_file_menu_lists_clear_and_quit_with_their_shortcuts() {
        let app = app();
        let model = app.scene().menu_model();
        assert_eq!(model.menus.len(), 1);
        let file = &model.menus[0];
        assert_eq!(file.title, "File");
        let entries: Vec<_> = file
            .items
            .iter()
            .filter(|item| !item.is_separator)
            .map(|item| (item.label.as_str(), item.shortcut.as_str(), item.enabled))
            .collect();
        assert_eq!(
            entries,
            [
                ("Clear tasks", "Ctrl+Shift+Delete", true),
                ("Save tasks", "Ctrl+S", true),
                ("Restore tasks", "Ctrl+O", true),
                ("Quit", "Alt+F4", true)
            ]
        );
        assert!(file.items.iter().any(|item| item.is_separator));
    }

    #[test]
    fn quit_comes_from_the_hotkey_and_from_the_menu_command() {
        let mut app = app();
        app.tap(Key::F4);
        assert!(!app.engine.exiting());
        app.chord(&[Key::AltLeft], Key::F4);
        assert!(app.engine.exiting());

        let mut app = self::app();
        let quit = app.scene().quit_command;
        let mut commands = std::mem::take(&mut app.engine.scenes.commands);
        app.engine
            .scenes
            .active_mut::<NotesScene>()
            .unwrap()
            .run_command(quit, &mut commands);
        app.engine.scenes.commands = commands;
        assert!(app.engine.exiting());
    }

    #[test]
    fn resizing_the_window_reflows_the_layout() {
        let mut app = app();
        let controls = app.scene().controls();
        let list = app.bounds(controls.tasks);
        let status = app.bounds(controls.status);

        app.engine.resize([1280, 800], 1.);
        app.tick();
        let wide = app.bounds(controls.tasks);
        assert!(wide.width > list.width + 300., "{list:?} -> {wide:?}");
        assert!(wide.height > list.height + 150., "{list:?} -> {wide:?}");
        let status_after = app.bounds(controls.status);
        assert_eq!(status_after.width, 1280.);
        assert!(
            (status_after.bottom() - 800.).abs() < 0.5,
            "{status_after:?}"
        );
        assert!((status.bottom() - 640.).abs() < 0.5, "{status:?}");

        app.engine.resize([640, 480], 1.);
        app.tick();
        let small = app.bounds(controls.tasks);
        assert!(small.width < list.width && small.height < list.height);
        assert!(app.bounds(controls.sync).right() <= small.right() + 0.5);
        assert!((app.bounds(controls.status).bottom() - 480.).abs() < 0.5);

        // Still usable after the resize: a click lands on the moved Add button.
        app.focus_input();
        app.type_text("after resize");
        let add = app.scene().controls().add;
        app.click_on(add);
        assert_eq!(app.scene().tasks().last().unwrap(), "after resize");
    }

    #[test]
    fn a_frame_is_drawn_for_the_whole_ui() {
        let mut app = app();
        let frame = app.engine.tick(0.016);
        assert_eq!(frame.viewport.size(), vec2(960., 640.));
        assert!((frame.clear_color.g - 0.12).abs() < 1e-6);
    }

    #[test]
    fn heading_is_centered_and_first_task_starts_selected() {
        let mut app = app();
        let ui = &app.scene().ui;
        let heading = ui.find("heading").expect("heading");
        let align = ui
            .get::<Label>(heading)
            .map(|l| l.align)
            .or_else(|| {
                ui.get::<horizon::ui::layout_script::LayoutStyled<Label>>(heading)
                    .map(|s| s.inner.align)
            })
            .expect("heading label");
        assert_eq!(align, Origin::Top);

        let tasks = app.scene().controls().tasks;
        assert_eq!(
            ui.get::<ListBox<String>>(tasks)
                .unwrap()
                .selected_indices(),
            &[0]
        );

        app.focus_input();
        app.type_text("Keep selection");
        app.tap(Key::Enter);
        assert_eq!(
            app.scene()
                .ui
                .get::<ListBox<String>>(tasks)
                .unwrap()
                .selected_indices(),
            &[0]
        );

        app.chord(&[Key::ControlLeft, Key::ShiftLeft], Key::Delete);
        assert!(
            app.scene()
                .ui
                .get::<ListBox<String>>(tasks)
                .unwrap()
                .selected_indices()
                .is_empty()
        );
    }
}
