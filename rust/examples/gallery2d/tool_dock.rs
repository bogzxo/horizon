//! The files of a game with a sheet, a log and the times of its frames below their names (`tool-dock`).
//!
//! One [`View`] is all of the panel. Its first line has the names of the pages, the way to the folder, a field to search in and a slider
//! for the size of the cards, which stand beside each other with [`Parts::along`]. The cards are only made when they are drawn, so there
//! may be a hundred thousand of them. The places of the meadow are a list with columns, whose titles stay above it. The log takes what is
//! new in a [`LogFeed`], and the lanes show who worked when.

use std::rc::Rc;

use horizon::graphics::Filter;
use horizon::prelude::*;
use horizon_ui::controls::{Breadcrumbs, Tool};
use horizon_ui::lists::{Card, CardSource, LineCell, LineSign, LineSource, LineTool, ListLine};
use horizon_ui::log_view::{LogFeed, LogView};
use horizon_ui::look::{Family, Icon, Ink, height};
use horizon_ui::prelude::*;
use horizon_ui::sprite_sheet::{SheetClip, SpriteSheetView};
use horizon_ui::theme::Tone;
use horizon_ui::time_lanes::{Lane, Limit, Stretch, TimeLanes};
use horizon_ui::view::{Asks, Cards, Field, Parts, Rows, Said, View, ViewModel};

use crate::{Control, GalleryScene};

const PAGES: &str = "pages";
const WAY: &str = "way";
const SEARCH: &str = "search";
const SIZE: &str = "size";
const KINDS: &str = "kinds";
const BODY: &str = "body";
const PLACES: &str = "places";

/// The time of a frame in the example.
const FRAME: f32 = 25.0;
/// How often the game says something, in seconds.
const SPEAKS: f32 = 1.4;
const SIDE: u32 = 16;
const STEPS: u32 = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Files,
    Places,
    Sheet,
    Log,
    Frame,
}

const NAMES: [(Page, &str); 5] =
    [(Page::Files, "Files"), (Page::Places, "Places"), (Page::Sheet, "Sheet"), (Page::Log, "Log"), (Page::Frame, "Frame")];

/// A firefly on its way: `at` is how far its wings are, from 0 to 1.
fn firefly(x: u32, y: u32, at: f32, hue: f32) -> [u8; 4] {
    let (dx, dy) = (x as f32 - 7.5, y as f32 - 8.5);
    let body = (dx / 2.6).powi(2) + (dy / 4.2).powi(2);
    let lift = (at * std::f32::consts::TAU).sin() * 3.0;
    let wing = ((dx.abs() - 4.4) / 3.0).powi(2) + ((dy + 2.0 + lift) / 2.1).powi(2);
    if body < 1.0 {
        let glow = if dy > 0.5 { [255.0, 226.0 - 60.0 * hue, 120.0 + 100.0 * hue] } else { [66.0, 58.0, 84.0] };
        return [glow[0] as u8, glow[1] as u8, glow[2] as u8, 255];
    }
    if wing < 1.0 { [170, 200, 235, 170] } else { [0; 4] }
}

/// The wings of it in several steps beside each other.
fn sheet() -> Option<Image> {
    let pixel = |x: u32, y: u32| firefly(x % SIDE, y, (x / SIDE) as f32 / STEPS as f32, 0.2);
    let pixels = (0..SIDE).flat_map(|y| (0..SIDE * STEPS).flat_map(move |x| pixel(x, y)));
    Image::from_rgba(SIDE * STEPS, SIDE, pixels.collect::<Vec<_>>(), Filter::Nearest).ok()
}

/// The files that the search leaves. One is made at a time, when it is drawn.
struct Files {
    left: Vec<usize>,
    images: Rc<[Image]>,
}

const KINDS_OF_FIREFLY: [&str; 6] = ["meadow", "pond", "forest", "winter", "lantern", "sleeping"];

fn name_of(file: usize) -> String {
    format!("{}_{:05}", KINDS_OF_FIREFLY[file % KINDS_OF_FIREFLY.len()], file)
}

impl CardSource for Files {
    fn count(&self) -> usize {
        self.left.len()
    }

    fn card(&self, at: usize, _pixels: f32) -> Card {
        let file = self.left[at];
        let card = Card::new(name_of(file)).that_says("firefly, 16 \u{d7} 16");
        match self.images.get(file % (self.images.len() + 1)) {
            Some(image) => card.with_image(image.clone()),
            None => card.with_sign(Icon::SCRIPT, Tone::Accent).with_badge("1 test", ""),
        }
    }

    fn tip(&self, at: usize) -> Option<String> {
        Some(format!("art/fireflies/{}.png", name_of(self.left[at])))
    }
}

/// Where something is in the meadow. A line is made when it comes into sight.
struct Places {
    chosen: Option<usize>,
}

/// What a place is for, with its icon and its color.
const KINDS_OF_PLACE: [(&str, Icon, [u8; 3]); 3] =
    [("Lantern", Icon::LIGHT, [236, 186, 92]), ("Pond", Icon::WATER, [98, 164, 226]), ("Burrow", Icon::MARKER, [186, 142, 214])];

impl LineSource for Places {
    fn count(&self) -> usize {
        10_000
    }

    fn line(&self, at: usize) -> ListLine {
        let (kind, icon, color) = KINDS_OF_PLACE[at % KINDS_OF_PLACE.len()];
        let is_in_water = at % 7 == 3;
        let tags = [("night", at % 2 == 0), ("quiet", at % 3 == 0)];
        let tags = tags.into_iter().filter(|(_, is_there)| *is_there).map(|(tag, _)| (tag.to_owned(), Ink::default()));
        ListLine {
            sign: Some(LineSign::Disc(icon, color)),
            name: format!("{kind} {}", at + 1),
            is_selected: self.chosen == Some(at),
            tools: is_in_water.then(|| LineTool::new(Icon::CHECK, "Move it to the shore")).into_iter().collect(),
            cells: vec![
                if is_in_water { LineCell::new("Under water").in_tone(Tone::Warning) } else { LineCell::default() },
                LineCell::default().with_labels(tags.collect()),
                LineCell::new(format!("{}, {}", at % 100, at / 100)),
            ],
            ..ListLine::default()
        }
    }
}

struct Dock {
    page: Page,
    search: String,
    size: f32,
    chosen: Option<usize>,
    place: Option<usize>,
    files: Rc<Files>,
    images: Rc<[Image]>,
    sheet: Option<Image>,
    clip: SheetClip,
    log: LogFeed,
    since: f32,
    asks: Asks,
}

impl Dock {
    fn new() -> Self {
        let images = (0..5).filter_map(|kind| {
            let pixels = (0..SIDE).flat_map(|y| (0..SIDE).flat_map(move |x| firefly(x, y, kind as f32 * 0.21, kind as f32 * 0.25)));
            Image::from_rgba(SIDE, SIDE, pixels.collect::<Vec<_>>(), Filter::Nearest).ok()
        });
        let images: Rc<[Image]> = images.collect();
        let mut log = LogFeed::new(500);
        log.push("The meadow is loaded", Tone::Neutral);
        let mut dock = Self {
            page: Page::Files,
            search: String::new(),
            size: 0.5,
            chosen: Some(1),
            place: Some(3),
            files: Rc::new(Files { left: Vec::new(), images: Rc::clone(&images) }),
            images,
            sheet: sheet(),
            clip: SheetClip { cell: [SIDE; 2], first: 0, count: STEPS, speed: 9.0, repeats: true },
            log,
            since: 0.0,
            asks: Asks::default(),
        };
        dock.find(String::new());
        dock
    }

    fn find(&mut self, search: String) {
        let left = (0..100_000).filter(|file| search.is_empty() || name_of(*file).contains(&search)).collect();
        self.files = Rc::new(Files { left, images: Rc::clone(&self.images) });
        (self.search, self.chosen) = (search, None);
        self.asks.top(BODY);
    }

    fn lanes(&self) -> Vec<Lane> {
        let part = |from: f32, long: f32, says: &str, family| Stretch {
            from,
            long,
            ink: Ink::Kind(family),
            says: format!("{says} {long:.1} ms"),
            tip: format!("{says}\n{long:.2} ms, from {from:.2} ms on"),
            least: 24.0,
            begun: None,
        };
        let task = |from: f32, long: f32, says: &str, begun: [f32; 2]| Stretch { begun: Some(begun), ..part(from, long, says, Family::Motion) };
        let lane = |name: &str, stretches| Lane { stretches, ..Lane::new(name) };
        vec![
            lane("Game", vec![part(0.0, 3.2, "Wings", Family::Script), part(3.3, 2.0, "Light", Family::Script)]),
            lane("GPU", vec![part(4.0, 5.5, "Meadow", Family::Weather), part(9.6, 2.4, "Glow", Family::Weather)]),
            lane("Worker 1", vec![task(1.2, 4.0, "Paths", [0.8, 6.4])]),
            lane("Worker 2", vec![task(2.0, 6.0, "Grass", [1.4, 9.2])]),
        ]
    }
}

impl ViewModel for Dock {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        let pages = NAMES.map(|(page, name)| Tool::tab(name, name, page == self.page));
        parts.tools(PAGES, pages.to_vec());
        match self.page {
            Page::Files => {
                parts.along_in(90.0, f32::MAX);
                parts.own(WAY, Some(height::BUTTON), || Breadcrumbs::with_parts(["meadow", "art", "fireflies"]), |_| {});
                parts.along_in(120.0, 300.0);
                parts.field(SEARCH, Field { hint: "Search fireflies", is_search: true, ..Field::new(&self.search) });
                parts.along_in(84.0, 84.0);
                parts.slider(SIZE, self.size, "The size of the cards\nAt its left end they are a list");
            }
            Page::Log => {
                parts.along();
                let kind = |name: &str, tone: Option<Tone>| Tool::choice(name, name, self.log.only() == tone);
                parts.tools(KINDS, vec![kind("All", None), kind("Warnings", Some(Tone::Warning)), kind("Errors", Some(Tone::Danger))]);
            }
            Page::Places | Page::Sheet | Page::Frame => {}
        }
        parts.below();
        match self.page {
            Page::Files => {
                let files = Rc::clone(&self.files) as Rc<dyn CardSource>;
                parts.cards(BODY, Cards::new(files).chosen(self.chosen).sized(self.size).empty("No firefly has that name"));
            }
            Page::Places => {
                let places = Rc::new(Places { chosen: self.place });
                let columns = [("Problem", 0.22), ("Tags", 0.2), ("Position", 0.2)];
                parts.list(PLACES, Rows::new(places).chosen(self.place).columns("Place", &columns));
            }
            Page::Sheet => parts.own("sheet", None, SpriteSheetView::new, |view| view.show(self.sheet.as_ref(), self.clip, false)),
            Page::Log => {
                parts.own("log", None, || LogView::new("Nothing was said yet").with_signs().that_clears(), |log| log.show(&self.log));
            }
            Page::Frame => {
                let limit = Limit { at: 1000.0 / 60.0, says: "16.7 ms, 60 FPS".into() };
                parts.own("frame", None, || TimeLanes::new(FRAME).with_limits(vec![limit]), |lanes| lanes.set_lanes(self.lanes()));
            }
        }
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match (part, said) {
            (PAGES, Said::Pressed(name)) => {
                self.page = NAMES.iter().find(|(_, title)| *title == name).map_or(self.page, |(page, _)| *page);
            }
            (KINDS, Said::Pressed(name)) => self.log.show_only(match &*name {
                "Warnings" => Some(Tone::Warning),
                "Errors" => Some(Tone::Danger),
                _ => None,
            }),
            (SEARCH, Said::Typed(text)) => self.find(text),
            (SIZE, Said::Slid(size)) => self.size = size,
            (BODY, Said::Chose(at)) => self.chosen = at,
            (PLACES, Said::Chose(at)) => self.place = at,
            ("sheet", Said::Own(Action::Selected(first))) => {
                self.clip.first = first as u32;
                self.clip.count = self.clip.count.min(STEPS - self.clip.first);
            }
            ("sheet", Said::Own(Action::Command(last))) => self.clip.count = last as u32 + 1 - self.clip.first,
            ("log", Said::Own(Action::Custom(_))) => self.log.clear(),
            _ => {}
        }
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }

    fn passed(&mut self, _ctx: &mut EventCtx, dt: f32) -> bool {
        self.since += dt;
        if self.since < SPEAKS {
            return false;
        }
        self.since = 0.0;
        let (says, tone) = match self.log.len() % 4 {
            0 => ("The lantern has no light, an error in lantern.hor", Tone::Danger),
            1 => ("A firefly came out of the grass", Tone::Neutral),
            2 => ("Two fireflies are at the same place", Tone::Warning),
            _ => ("The pond is quiet", Tone::Neutral),
        };
        self.log.push(says, tone);
        self.page == Page::Log
    }
}

pub struct ToolDock {
    ui: Ui,
    dock: WidgetId,
}

impl ToolDock {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let dock = ui.add(View::of(Dock::new()));
        ui.set_focus(Some(dock));
        Self { ui, dock }
    }
}

impl GalleryScene for ToolDock {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let (edge, room) = (24.0, ctx.viewport);
        let high = (room.height - 64.0 - 72.0).clamp(160.0, 420.0);
        let place = Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(edge, 64.0),
            size: vec2(room.width - edge * 2.0, high),
            ..Style::default()
        };
        self.ui.set_style(self.dock, place);
        self.ui.update(ctx.input, room, dt);
        self.ui.drain_actions().for_each(drop);
        if self.ui.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
    }

    fn controls(&self) -> Vec<Control> {
        [
            ("Click", "a page, a card, or the first frame in the sheet"),
            ("Drag", "over the sheet to its last frame"),
            ("Arrow keys", "another card or frame"),
            ("Tab", "to the next part"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
