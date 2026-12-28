//! Opens the window that a program asks for, and has it work while the program waits.
use crate::asks;
use crate::lent::Lent;
use crate::saves::Saves;
use crate::steps::Steps;
use crate::window::{App, Shared};
use hidl_runtime::vm::Vm;
use hidl_std::ui::{self, Host, Window};
use horizon::desktop::DesktopConfig;
use horizon::ui::platform::PlatformDialogs;
use horizon::{CaptureOptions, EngineConfig, Events, GameEngine, Opened};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

struct Open {
    engine: Opened<App>,
    window: Rc<Window>,
    shared: Rc<Shared>,
    lent: Lent,
    saves: Option<Saves>,
}

#[derive(Default)]
pub struct Desk {
    /// The system lets a program have this once.
    events: Option<Events>,
    open: Option<Open>,
    /// What is done in the window without anybody at it.
    steps: Option<Steps>,
}

impl Desk {
    pub fn new() -> Self {
        Self { steps: Steps::from_environment(), ..Self::default() }
    }

    fn open(&mut self, window: Window) {
        if self.open.is_some() {
            window.fail("Only one window can be open at a time");
            return;
        }
        match self.made(&window) {
            Ok((lent, events)) => {
                let (window, shared) = (Rc::new(window), Rc::new(Shared::default()));
                let folder = hidl_std::project_root().or_else(|| std::env::current_dir().ok()).unwrap_or_default();
                let config = EngineConfig::new(window.title.clone(), window.size[0] as u32, window.size[1] as u32).application();
                let mut engine = GameEngine::new(config).with_capture(CaptureOptions::from_env());
                if !asks::is_quiet() {
                    engine.desktop = DesktopConfig { persist_bounds: Some(name(&window.title, &folder)), ..engine.desktop };
                    PlatformDialogs::register_native();
                }
                let app = App::new(window.clone(), lent.clone(), shared.clone(), folder);
                let engine = engine.open(&events, app);
                self.events = Some(events);
                let saves = Saves::of_the_program(shared.wake.clone());
                self.open = Some(Open { engine, window, shared, lent, saves });
            }
            Err(why) => window.fail(why),
        }
    }

    fn made(&mut self, _: &Window) -> Result<(Lent, Events), String> {
        let lent = Lent::new()?;
        let events = match self.events.take() {
            Some(events) => events,
            None => Events::new().map_err(|why| format!("Can't open a window: {why}"))?,
        };
        Ok((lent, events))
    }
}

impl Host for Desk {
    fn rest(&mut self, vm: &mut Vm, most: Duration) {
        while let Some(window) = ui::wanted() {
            self.open(window);
        }
        let (Some(open), Some(events)) = (&mut self.open, &mut self.events) else {
            while let Some(question) = ui::asked() {
                asks::without_window(&question);
            }
            std::thread::sleep(most.min(Duration::from_millis(1)));
            return;
        };
        if let (Some(saves), Some(app)) = (&mut open.saves, open.engine.engine().top_scene_mut::<App>())
            && let Some(done) = saves.go_on(vm, || app.let_go())
        {
            app.reloaded(done);
        }
        if open.shared.drawn.get() != Some(vm.runs()) {
            open.engine.redraw();
        }
        let engine = &mut open.engine;
        let steps = &mut self.steps;
        let is_there = open.lent.during(vm, || {
            let most = steps.as_mut().map_or(most, |steps| steps.go_on(engine).min(most));
            engine.pump(events, most)
        });
        match is_there {
            Ok(true) => {}
            Ok(false) => {
                let Some(Open { engine, window, shared, .. }) = self.open.take() else { return };
                drop(engine);
                window.close(shared.code.get());
            }
            Err(why) => {
                let Some(Open { engine, window, .. }) = self.open.take() else { return };
                drop(engine);
                window.fail(format!("Window closed unexpectedly: {why}"));
            }
        }
    }
}

/// What the place of the window is kept under, so it opens the next time where it was. Two programs may have the same title.
fn name(title: &str, folder: &std::path::Path) -> String {
    let mut hash = DefaultHasher::new();
    (folder, std::env::current_exe().unwrap_or_else(|_| PathBuf::new())).hash(&mut hash);
    let title: String = title.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).take(40).collect();
    format!("{} {:08x}", if title.trim().is_empty() { "HIDL" } else { title.trim() }, hash.finish() as u32)
}
