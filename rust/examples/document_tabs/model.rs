//! A tab owns its editable UI even across host transfers. Titles are presentation only.
use horizon::{
    prelude::*,
    secondary::{
        DocumentWindow, SecondaryCloseReason, SecondaryWindowEvent, SecondaryWindowId,
        SecondaryWindowQueue, SecondaryWindowRequest,
    },
    ui::{
        Ui, WidgetId,
        choices::{TabItem, TabStrip},
        controls::TextBox,
    },
};
use std::collections::HashMap;
pub struct Page {
    pub editor: WidgetId,
    pub ui: Option<Ui>,
    window: Option<DocumentWindow>,
    /// The host window of a detached tab once it is open, for targeted edits and closes.
    pub window_id: Option<SecondaryWindowId>,
    prior_active: Option<String>,
    pub title: String,
    /// What the OS window of a detached tab is called, when it must differ from the tab title (a probe finds its
    /// own window by it). The tab keeps `title`.
    pub window_title: Option<String>,
    /// Why the last window of this tab closed: the OS close request or the app asking for it.
    pub last_close: Option<SecondaryCloseReason>,
}
pub struct Pages {
    pub docs: HashMap<String, Page>,
    order: Vec<String>,
    pub notice: String,
}
impl Pages {
    pub fn new(entries: &[(&str, &str, &str)]) -> (Self, TabStrip<String>) {
        let mut docs = HashMap::new();
        let mut order = Vec::new();
        let mut tabs = Vec::new();
        for &(id, title, text) in entries {
            let mut ui = Ui::new();
            let editor = ui.add(TextBox::new(text));
            ui.set_style(
                editor,
                horizon::layout::Style {
                    anchor: Origin::TopLeft,
                    pivot: Some(Origin::TopLeft),
                    position: vec2(20., 115.),
                    size: vec2(500., 42.),
                    ..Default::default()
                },
            );
            ui.set_focus(Some(editor));
            assert!(
                docs.insert(
                    id.to_owned(),
                    Page {
                        editor,
                        ui: Some(ui),
                        window: None,
                        window_id: None,
                        prior_active: None,
                        title: title.into(),
                        window_title: None,
                        last_close: None,
                    }
                )
                .is_none()
            );
            order.push(id.to_owned());
            tabs.push(TabItem::new(id.to_owned(), title).with_closable(false));
        }
        (
            Self {
                docs,
                order,
                notice: String::new(),
            },
            Self::strip(tabs),
        )
    }
    /// A strip that also reports the live tear-off preview (C# `OnTearOffMove` and `OnTearOffCancel`); the detach
    /// itself stays the one `TabEvent::TearOff` at the drop.
    pub fn strip(tabs: Vec<TabItem<String>>) -> TabStrip<String> {
        let mut strip = TabStrip::new(tabs);
        strip.set_tear_off_tracking(true);
        strip
    }
    fn sync(&mut self, strip: &TabStrip<String>) {
        let mut visible = strip.tabs().iter();
        for id in &mut self.order {
            if self.docs[id].window.is_none() {
                *id = visible.next().unwrap().id.clone();
            }
        }
    }
    pub fn detach(
        &mut self,
        strip: &mut TabStrip<String>,
        index: usize,
        queue: Option<&SecondaryWindowQueue>,
    ) {
        self.sync(strip);
        let Some(tab) = strip.tabs().get(index) else {
            return;
        };
        let page = self.docs.get_mut(&tab.id).unwrap();
        let Some(ui) = page.ui.take() else { return };
        page.last_close = None;
        let request = SecondaryWindowRequest::new(
            page.window_title.as_deref().unwrap_or(&page.title),
            640,
            360,
        );
        page.prior_active = strip.active_tab().map(|tab| tab.id.clone());
        page.window = Some(DocumentWindow::open(queue, request, ui));
        strip.tabs_mut()[index].closable = true;
        strip.close_tab(index);
        self.notice = format!("Opening {}", page.title);
    }
    pub fn reclaim(&mut self) {
        for p in self.docs.values_mut() {
            if let Some(window) = &mut p.window {
                window.close();
            }
        }
    }
    pub fn pump(&mut self, strip: &mut TabStrip<String>) {
        self.sync(strip);
        for id in self.order.clone() {
            for event in self.events(&id) {
                if self.settle(strip, &id, event) {
                    break;
                }
            }
        }
    }
    /// What the host has said about the window of `id` since the last call.
    pub fn events(&mut self, id: &str) -> Vec<SecondaryWindowEvent> {
        self.docs
            .get_mut(id)
            .and_then(|page| page.window.as_mut())
            .map(DocumentWindow::drain_events)
            .unwrap_or_default()
    }
    /// Takes one host event for the tab `id`. Returns true when the window is over and the UI is back in the tab.
    pub fn settle(
        &mut self,
        strip: &mut TabStrip<String>,
        id: &str,
        event: SecondaryWindowEvent,
    ) -> bool {
        let page = self.docs.get_mut(id).unwrap();
        let failed = matches!(
            &event,
            SecondaryWindowEvent::OpenFailed { .. }
                | SecondaryWindowEvent::UnsupportedPlatform { .. }
        );
        let (returned, message) = match event {
            SecondaryWindowEvent::Opened { id: opened, .. } => {
                page.window_id = Some(opened);
                self.notice = format!("Detached {}", page.title);
                return false;
            }
            SecondaryWindowEvent::Closed { ui, reason, .. } => {
                page.last_close = Some(reason);
                (ui, "Reattached".to_owned())
            }
            SecondaryWindowEvent::OpenFailed { ui, error, .. } => {
                (ui, format!("Window failed: {error}"))
            }
            SecondaryWindowEvent::UnsupportedPlatform { ui, .. } => {
                (ui, "Secondary windows unavailable".to_owned())
            }
            _ => return false,
        };
        page.window = None;
        page.window_id = None;
        page.window_title = None;
        let previous = page.prior_active.take();
        let desired = if failed {
            previous.unwrap_or_else(|| id.to_owned())
        } else {
            id.to_owned()
        };
        let mut ui = returned.expect("Document host lost the editable UI");
        ui.set_focus(Some(page.editor));
        page.ui = Some(ui);
        self.notice = format!("{message} - {}", page.title);
        let items = self
            .order
            .iter()
            .filter(|id| self.docs[*id].ui.is_some())
            .map(|id| TabItem::new(id.clone(), self.docs[id].title.clone()).with_closable(false))
            .collect();
        *strip = Self::strip(items);
        let index = strip
            .tabs()
            .iter()
            .position(|t| t.id == desired)
            .or_else(|| strip.tabs().iter().position(|t| t.id == id))
            .unwrap();
        strip.set_active(index);
        true
    }
}
