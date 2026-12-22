//! Edit a tab, drag it vertically into a new window, then close it or press F6 to reclaim.
#[path = "document_tabs/model.rs"]
mod model;
#[path = "document_tabs/probe.rs"]
mod probe;
use horizon::{
    layout::Style,
    prelude::*,
    secondary::{SecondaryWindowQueue, document_ancestors, open_document_folder},
    ui::{
        Ui, WidgetId,
        choices::TabStrip,
        dialogs::{Dialog, DialogChoice, DialogOutcome},
        panels::{ProxyEvent, TabEvent, TabTearEvent, TitleBar},
    },
};
use model::Pages;
use std::path::PathBuf;
struct Desktop {
    chrome: Ui,
    tabs: WidgetId,
    bar: WidgetId,
    pages: Pages,
    folders: Option<(WidgetId, Vec<PathBuf>)>,
    /// Where the documents are: this package, or the owned folder a live probe made.
    root: PathBuf,
    probe: Option<probe::Probe>,
    /// Tear-off previews seen since a probe last looked, kept only while one runs.
    tear: Vec<TabTearEvent>,
}
impl Desktop {
    fn new() -> Self {
        let mut chrome = Ui::new();
        let bar = chrome.add(TitleBar::new("Documents"));
        let (pages, strip) = Pages::new(&[
            (
                "examples/hello_desktop_app.rs",
                "Desktop",
                "Editable desktop notes",
            ),
            ("examples/gallery2d.rs", "Gallery", "Gallery notes"),
            ("examples/web_canvas.rs", "Canvas", "Canvas notes"),
        ]);
        let tabs = chrome.add(strip);
        for (id, y) in [(bar, 0.), (tabs, 46.)] {
            chrome.set_style(
                id,
                Style {
                    anchor: Origin::TopLeft,
                    pivot: Some(Origin::TopLeft),
                    position: vec2(0., y),
                    size: vec2(0., 42.),
                    fill: horizon::layout::Fill::Horizontal,
                    ..Default::default()
                },
            );
        }
        Self {
            chrome,
            tabs,
            bar,
            pages,
            folders: None,
            root: std::env::var_os("HORIZON_DOCUMENT_TABS_ROOT")
                .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from),
            tear: Vec::new(),
            probe: std::env::var_os("HORIZON_DOCUMENT_TABS_DIR")
                .map(|dir| probe::Probe::new(dir.into())),
        }
    }
    fn active(&self) -> Option<String> {
        self.chrome
            .get::<TabStrip<String>>(self.tabs)?
            .active_tab()
            .map(|t| t.id.clone())
    }
    fn folders(&mut self, path: &str) {
        let paths = document_ancestors(path);
        if paths.is_empty() || self.folders.is_some() {
            return;
        }
        let choices = paths
            .iter()
            .map(|p| DialogChoice::new(p.display().to_string()))
            .chain([DialogChoice::new("Cancel")])
            .collect();
        let id = self
            .chrome
            .add(Dialog::popup("Open folder", "Choose an ancestor", choices));
        self.chrome.set_modal(id, true);
        self.chrome.set_focus(Some(id));
        self.folders = Some((id, paths));
    }
}
impl Scene for Desktop {
    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        let mut probe = self.probe.take();
        if let Some(p) = probe.as_mut() {
            p.frame(self, c);
        }
        let path = self
            .active()
            .map(|id| self.root.join(id).display().to_string())
            .unwrap_or_default();
        self.chrome
            .get_mut::<TitleBar>(self.bar)
            .unwrap()
            .proxy_path = path.clone();
        match probe.as_mut() {
            Some(p) => p.chrome(&mut self.chrome, c, dt),
            None => c.update_ui(&mut self.chrome, dt),
        }
        for (_, action) in self.chrome.drain_actions().collect::<Vec<_>>() {
            c.apply_ui_action(&action);
        }
        let strip = self.chrome.get_mut::<TabStrip<String>>(self.tabs).unwrap();
        for ev in strip.take_tear_off_events() {
            if probe.is_some() {
                self.tear.push(ev);
            }
            match ev {
                TabTearEvent::Move { index, position } => {
                    self.pages.notice = format!(
                        "Tearing off tab {index} at {:.0},{:.0}",
                        position.x, position.y
                    )
                }
                TabTearEvent::Cancel => self.pages.notice = "Tear-off cancelled".into(),
                TabTearEvent::Drop { .. } => {}
            }
        }
        for ev in strip.take_tab_events() {
            if let TabEvent::TearOff { index, .. } = ev {
                self.pages
                    .detach(strip, index, c.resources.get::<SecondaryWindowQueue>());
            }
        }
        let probe_f6 = probe.as_mut().is_some_and(|p| std::mem::take(&mut p.f6));
        if c.input.pressed(Key::F6) || probe_f6 {
            self.pages.reclaim();
        }
        self.pages.pump(strip);
        for ev in self
            .chrome
            .get_mut::<TitleBar>(self.bar)
            .unwrap()
            .take_proxy_events()
        {
            match ev {
                ProxyEvent::Menu(_) => self.folders(&path),
                ProxyEvent::Drag(path, _) => self.pages.notice = format!("Dragging {path}"),
                ProxyEvent::Drop(path, _) => self.pages.notice = format!("Dropped {path}"),
                ProxyEvent::Cancel => self.pages.notice = "Drag cancelled".into(),
            }
        }
        if let Some((id, _)) = &self.folders {
            if let Some(outcome) = self
                .chrome
                .get::<Dialog>(*id)
                .and_then(Dialog::outcome)
                .cloned()
            {
                let (id, paths) = self.folders.take().unwrap();
                self.chrome.set_modal(id, false);
                self.chrome.remove(id);
                if let DialogOutcome::Choice { index, .. } = outcome
                    && let Some(folder) = paths.get(index)
                {
                    self.pages.notice = match open_document_folder(folder) {
                        Ok(()) => format!("Opening {}", folder.display()),
                        Err(e) => e.to_string(),
                    };
                }
            }
        } else if let Some(id) = self.active() {
            let page = self.pages.docs.get_mut(&id).unwrap();
            let ui = page.ui.as_mut().unwrap();
            if ui.focused().is_none() && c.input.mouse.y < 90. {
                ui.set_focus(Some(page.editor));
            }
            match probe.as_mut() {
                Some(p) => p.page(&id, ui, c, dt),
                None => c.update_ui(ui, dt),
            }
            ui.drain_actions().for_each(drop);
        }
        self.probe = probe;
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, frame: &mut Frame) {
        if let Some(id) = self.active() {
            frame.draw_ui(self.pages.docs.get_mut(&id).unwrap().ui.as_mut().unwrap());
        }
        frame.draw_ui(&mut self.chrome);
        let _ = frame.ui_canvas.text(
            &Font::ui(),
            &format!(
                "Drag a tab down to detach. F6 brings all tabs back.  {}",
                self.pages.notice
            ),
            vec2(20., 192.),
            14.,
            Color::WHITE,
        );
    }
}
fn main() -> Result<(), horizon::RunError> {
    let mut config = EngineConfig::new("Document tabs", 960, 560).application();
    config.window.decorations = false;
    let result = GameEngine::new(config).run(Desktop::new());
    if probe::FAILED.load(std::sync::atomic::Ordering::SeqCst) {
        std::process::exit(1);
    }
    result
}
