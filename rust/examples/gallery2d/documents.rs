//! The room of a program for documents: a list of texts at the side, what happened below, and the texts in one group of tabs or in
//! two. All that a program has to do for it is here, which is little, since the workbench sees to the pointer and the keyboard.

use horizon::docking::{DockPane, DockSide};
use horizon::prelude::*;
use horizon::ui::choices::{TabItem, TabStrip};
use horizon::ui::containers::Splitter;
use horizon::ui::dock_widget::{DockHost, DockPaneView};
use horizon::ui::editor::CodeEditor;
use horizon::ui::lists::{LineList, ListLine, TabStripView};
use horizon::ui::log_view::{LogLine, LogView};
use horizon::ui::panels::{FrameLook, WindowFrame};
use horizon::ui::prelude::*;
use horizon::ui::workbench::{SecondRow, TabDone, Workbench};

use super::{Control, GalleryScene};

const TEXTS: [(&str, &str); 4] = [
    ("Shore.txt", "The tide is out.\nTwo boats lie on their sides,\nand somebody has left a lamp on.\n"),
    ("Harbour.txt", "Six in the morning.\nThe crane turns once\nand nobody looks up.\n"),
    ("Lighthouse.txt", "One flash, then a pause as long as a breath.\n"),
    ("Weather.txt", "Wind from the west, 12 m/s.\nRain after noon.\n"),
];

/// The texts whose tabs are in one group, and which of them is in front.
#[derive(Default)]
struct Group {
    tabs: Vec<usize>,
    front: usize,
}

pub struct Documents {
    ui: Ui,
    bench: WidgetId,
    /// The frame that a window of its own could have, behind the workbench.
    frame: WidgetId,
    files: WidgetId,
    log: WidgetId,
    /// The two editors in the middle, one for each group, and the text that is in each.
    editors: [WidgetId; 2],
    shown: [Option<usize>; 2],
    texts: Vec<String>,
    groups: [Group; 2],
    /// The group that somebody works in.
    front: usize,
    dragged: Option<(usize, usize)>,
    is_light: bool,
}

fn whole() -> Style {
    Style { fill: Fill::Both, anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), ..Default::default() }
}

/// A blue frame, with the light of glass on it or without.
fn glass(is_glass: bool) -> FrameLook {
    FrameLook::glass(Color::rgb(0.45, 0.72, 0.92), 80, is_glass, false, false)
}

/// The texts as rows of the list, those that are open marked with a dot.
fn rows(groups: &[Group; 2]) -> Vec<ListLine> {
    let row = |(at, (name, _)): (usize, &(&str, &str))| {
        let is_open = groups.iter().any(|group| group.tabs.contains(&at));
        ListLine { name: (*name).to_owned(), note: if is_open { "open" } else { "" }.to_owned(), ..ListLine::default() }
    };
    TEXTS.iter().enumerate().map(row).collect()
}

impl Documents {
    pub fn new() -> Self {
        let mut dock = DockHost::new();
        dock.set_chrome(false, 0.0, Splitter::GAP);
        dock.workspace_mut().set_has_center_slot(true);
        for (id, title, side, ratio) in [("texts", "Texts", DockSide::Left, 0.22), ("log", "Log", DockSide::Bottom, 0.25)] {
            let pane = DockPane { default_side: side, default_ratio: ratio, default_visible: true, ..DockPane::new(id) };
            let _ = dock.register_pane(pane, DockPaneView::new(id, title));
        }
        let mut add = |pane: &str, widget: Box<dyn FnOnce(&mut Ui) -> WidgetId>| {
            let mut ui = dock.ensure_pane_ui(pane);
            let id = widget(&mut ui);
            ui.set_style(id, whole());
            id
        };
        let files = add("texts", Box::new(|ui| ui.add(LineList::new("No texts"))));
        let log = add("log", Box::new(|ui| ui.add(LogView::new("Nothing has happened yet"))));
        let mut bench = Workbench::new(dock);
        let center = bench.ensure_center_ui();
        let editors = [0, 1].map(|_| center.add(CodeEditor::new("")));
        bench.set_center_editor(editors[0]);
        let mut ui = Ui::new();
        let frame = ui.add(WindowFrame::new(glass(true)));
        ui.set_visible(frame, false);
        let bench = ui.add(bench);
        ui.set_focus(Some(bench));
        let mut page = Self {
            ui,
            bench,
            frame,
            files,
            log,
            editors,
            shown: [None; 2],
            texts: TEXTS.iter().map(|(_, text)| (*text).to_owned()).collect(),
            groups: [Group { tabs: vec![0, 1, 3], front: 0 }, Group::default()],
            front: 0,
            dragged: None,
            is_light: false,
        };
        page.show();
        page
    }

    fn bench(&mut self) -> &mut Workbench {
        self.ui.get_mut(self.bench).expect("the workbench")
    }

    fn say(&mut self, what: String) {
        let log = self.log;
        if let Some(log) = self.bench().dock_host.ensure_pane_ui("log").get_mut::<LogView>(log) {
            log.push(LogLine::new(what));
        }
    }

    /// Gives the workbench the tabs of both groups, and each editor the text in front of its group.
    fn show(&mut self) {
        if self.groups[0].tabs.is_empty() {
            self.groups.swap(0, 1);
            self.front = 0;
        }
        if self.groups[1].tabs.is_empty() {
            self.front = 0;
        }
        let (editors, files) = (self.editors, self.files);
        for row in 0..2 {
            let group = &mut self.groups[row];
            group.front = group.front.min(group.tabs.len().saturating_sub(1));
            let front = group.tabs.get(group.front).copied();
            let tabs = group.tabs.iter().map(|&at| TabItem { closable: true, ..TabItem::new(at.to_string(), TEXTS[at].0) });
            let mut strip = TabStrip::new(tabs.collect::<Vec<TabItem<String>>>());
            strip.set_active(group.front);
            let before = std::mem::replace(&mut self.shown[row], front);
            let bench = self.ui.get_mut::<Workbench>(self.bench).expect("the workbench");
            bench.set_tabs_of(row, TabStripView::new(strip));
            let center = bench.ensure_center_ui();
            center.set_visible(editors[row], front.is_some());
            center.set_access_name(editors[row], front.map(|at| TEXTS[at].0));
            if before == front {
                continue;
            }
            if let Some(editor) = center.get_mut::<CodeEditor>(editors[row]) {
                // The text may have gone to the other editor already, which has it as it is written now.
                if let Some(before) = before {
                    self.texts[before] = editor.document().text();
                }
                editor.set_text(front.map_or("", |at| &self.texts[at]));
            }
        }
        let rows = rows(&self.groups);
        let (front, editor) = (self.front, editors[self.front]);
        let bench = self.bench();
        if let Some(files) = bench.dock_host.ensure_pane_ui("texts").get_mut::<LineList>(files) {
            files.set_lines(rows);
        }
        bench.ensure_center_ui().set_focus(Some(editor));
        self.front = front;
    }

    /// Where a tab goes that is let go at `point`: the other group, or a second one at the right.
    fn drop_at(&mut self, point: Vec2) -> Option<(usize, Rect)> {
        let (from, _) = self.dragged?;
        let is_split = !self.groups[1].tabs.is_empty();
        let places = self.places();
        let to = if is_split { 1 - from } else { 1 };
        let can_go = is_split || self.groups[from].tabs.len() > 1;
        (can_go && places[to].contains(point)).then_some((to, places[to]))
    }

    /// The two halves of the middle, in the window.
    fn places(&mut self) -> [Rect; 2] {
        let (_, body) = self.bench().center_rects();
        let half = (body.width * 0.5).floor();
        let left = Rect::new(body.x, body.y, half, body.height);
        let gap = Splitter::GAP;
        [left, Rect::new(left.right() + gap, body.y, (body.width - half - gap).max(0.0), body.height)]
    }

    fn arrange(&mut self) {
        let [left, right] = self.places();
        let is_split = !self.groups[1].tabs.is_empty();
        let (editors, front) = (self.editors, self.front);
        let bench = self.bench();
        bench.place_tab_rows(if is_split { SecondRow::Beside(right.x - left.x) } else { SecondRow::None }, front);
        let center = bench.ensure_center_ui();
        for (editor, place) in editors.into_iter().zip([left, right]) {
            let at = Vec2::new(place.x - left.x, 0.0);
            let split = Style { fill: Fill::None, position: at, size: place.size(), ..whole() };
            center.set_style(editor, if is_split { split } else { whole() });
        }
    }

    fn hear(&mut self) {
        let done = self.bench().drain_tab_events();
        let mut is_new = false;
        for (row, done) in done {
            let name = |page: &Self, at: usize| page.groups[row].tabs.get(at).map_or("", |&at| TEXTS[at].0);
            match done {
                TabDone::Chosen(at) => {
                    (self.groups[row].front, self.front) = (at, row);
                    is_new = true;
                }
                TabDone::Closed(at) => {
                    self.say(format!("{} is closed", name(self, at)));
                    self.groups[row].tabs.remove(at);
                    is_new = true;
                }
                TabDone::Kept(at) => self.say(format!("{} was clicked twice", name(self, at))),
                TabDone::Moved { from, to } => {
                    let group = &mut self.groups[row];
                    let front = group.tabs[group.front];
                    let moved = group.tabs.remove(from);
                    group.tabs.insert(to, moved);
                    group.front = group.tabs.iter().position(|&at| at == front).unwrap_or(0);
                }
                TabDone::Pulled(at) => self.dragged = Some((row, at)),
                TabDone::PulledTo(point) => {
                    let mark = self.drop_at(point).map(|(_, mark)| mark);
                    self.bench().mark_drop(mark);
                }
                TabDone::Dropped(point) => {
                    if let (Some((to, _)), Some((from, at))) = (self.drop_at(point), self.dragged) {
                        self.say(format!("{} goes to the other group", name(self, at)));
                        let moved = self.groups[from].tabs.remove(at);
                        self.groups[to].tabs.push(moved);
                        (self.groups[to].front, self.front) = (self.groups[to].tabs.len() - 1, to);
                    }
                    self.dragged = None;
                    is_new = true;
                }
                TabDone::PutBack => self.dragged = None,
            }
        }
        let files = self.files;
        for routed in self.bench().drain_routed_actions() {
            let Action::Selected(at) = routed.action else {
                continue;
            };
            if routed.widget != files || at >= TEXTS.len() {
                continue;
            }
            let row = (0..2).find(|&row| self.groups[row].tabs.contains(&at)).unwrap_or(self.front);
            let group = &mut self.groups[row];
            if !group.tabs.contains(&at) {
                group.tabs.push(at);
            }
            group.front = group.tabs.iter().position(|&tab| tab == at).unwrap_or(0);
            self.front = row;
            is_new = true;
        }
        if is_new {
            self.show();
        }
    }
}

impl GalleryScene for Documents {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        if ctx.input.pressed(Key::F4) {
            self.is_light = !self.is_light;
            self.ui.set_theme(if self.is_light { Theme::solstice_light() } else { Theme::solstice_dark() });
        }
        if ctx.input.pressed(Key::F5) {
            let is_shown = self.ui.is_visible(self.frame);
            let frame = self.ui.get_mut::<WindowFrame>(self.frame).expect("the frame");
            let was_glass = frame.look().glass;
            frame.set_look(glass(!is_shown || !was_glass));
            self.ui.set_visible(self.frame, !is_shown || was_glass);
        }
        self.arrange();
        let place = Style {
            size: (ctx.viewport.size() - vec2(40.0, 140.0)).max(vec2(100.0, 60.0)),
            position: vec2(20.0, 115.0),
            fill: Fill::None,
            ..whole()
        };
        let edge = WindowFrame::EDGE;
        let around = Style {
            size: place.size + vec2(edge * 2.0, WindowFrame::RAIL + edge),
            position: place.position - vec2(edge, WindowFrame::RAIL),
            ..place
        };
        self.ui.set_style(self.frame, around);
        self.ui.set_style(self.bench, place);
        self.ui.update(ctx.input, ctx.viewport, dt);
        self.hear();
    }

    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        f.draw_ui(&mut self.ui);
        super::workbench::caption(f, "Pull a tab to the right half of the text for a second group.");
    }

    fn controls(&self) -> Vec<Control> {
        vec![
            Control { input: "F4", action: "dark or light" },
            Control { input: "F5", action: "a frame of glass, one without, none" },
        ]
    }
}
