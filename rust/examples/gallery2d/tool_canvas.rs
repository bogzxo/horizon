//! A tool with a canvas (`tool-canvas`): a room that somebody furnishes, with the list of what is in it at the left and the values of
//! the chosen thing at the right.
//!
//! The three show the same few values, which only the model has: it is told what somebody wants and changes them, and the view is
//! described anew. In a narrow window the list and the values open over the canvas, with the buttons at the ends of the bar.
//! Everything can be done with the keyboard alone: Tab goes from part to part, on the canvas the arrow keys move what is chosen and
//! with Shift further, and Ctrl+A chooses everything.

use std::rc::Rc;

use horizon::prelude::*;
use horizon_ui::board::{Board, BoardEvent, BoardGround, BoardLink, BoardPage, BoardPart, tenths};
use horizon_ui::controls::Tool;
use horizon_ui::details::{Block, DetailsEvent, Holds, Page, PageRow};
use horizon_ui::lists::{Landing, LineSign, LineTool, ListLine, Taken};
use horizon_ui::look::{Family, Icon, Ink};
use horizon_ui::prelude::*;
use horizon_ui::theme::Tone;
use horizon_ui::units;
use horizon_ui::view::{Asks, Parts, Rows, Said, Side, View, ViewModel};

use crate::{Control, GalleryScene};

const LIST: &str = "things";
const BOARD: &str = "room";
const VALUES: &str = "values";
const ROOM: Vec2 = Vec2::new(520.0, 360.0);
/// How wide the columns are, and from which width on both have room beside the canvas.
const COLUMNS: [f32; 2] = [220.0, 260.0];
const NARROW: f32 = 820.0;

struct Thing {
    name: String,
    kind: &'static str,
    area: Rect,
    color: Color,
    is_hidden: bool,
    is_locked: bool,
}

struct Room {
    /// Those that lie below others first.
    things: Vec<Thing>,
    chosen: Vec<String>,
    /// Which parts of the values are closed.
    closed: Vec<String>,
    link: BoardLink,
    has_grid: bool,
    carried: Option<usize>,
    /// What can't be done, and why.
    refused: String,
    is_narrow: bool,
    /// What is open over the canvas of a narrow window.
    open: Option<Side>,
    asks: Asks,
}

impl Room {
    fn new() -> Self {
        let things = [
            ("Carpet", "Textile", [120.0, 90.0, 280.0, 190.0], [0x6B, 0x4F, 0x5E], true),
            ("Table", "Furniture", [180.0, 130.0, 160.0, 90.0], [0x8A, 0x63, 0x3F], false),
            ("Chair by the Window", "Furniture", [225.0, 228.0, 44.0, 44.0], [0x3F, 0x6A, 0x7A], false),
            ("Shelf", "Furniture", [20.0, 20.0, 30.0, 220.0], [0x5A, 0x5F, 0x66], false),
            ("Lamp", "Light", [420.0, 40.0, 40.0, 40.0], [0xC9, 0xA1, 0x4A], false),
        ];
        let things = things.map(|(name, kind, [x, y, wide, high], [r, g, b], is_locked)| Thing {
            name: name.to_owned(),
            kind,
            area: Rect::new(x, y, wide, high),
            color: Color::rgb8(r, g, b),
            is_hidden: false,
            is_locked,
        });
        Self {
            things: things.into(),
            chosen: vec!["Table".to_owned()],
            closed: Vec::new(),
            link: BoardLink::default(),
            has_grid: false,
            carried: None,
            refused: String::new(),
            is_narrow: false,
            open: None,
            asks: Asks::default(),
        }
    }

    /// The one whose values are shown.
    fn shown(&self) -> Option<&Thing> {
        let name = self.chosen.last()?;
        self.things.iter().find(|thing| thing.name == *name)
    }

    fn change(&mut self, change: impl FnOnce(&mut Thing)) {
        let name = self.chosen.last();
        if let Some(thing) = self.things.iter_mut().find(|thing| Some(&thing.name) == name) {
            change(thing);
        }
    }

    fn list(&self, parts: &mut Parts) {
        parts.head("head", "Room", vec![Tool::words(self.things.len().to_string())]);
        let lines: Vec<_> = self
            .things
            .iter()
            .map(|thing| ListLine {
                sign: Some(LineSign::Icon(Icon::GROUP, Ink::Kind(Family::Model))),
                name: thing.name.clone(),
                says: vec![(thing.kind.to_owned(), Tone::Neutral)],
                is_selected: self.chosen.contains(&thing.name),
                is_quiet: thing.is_hidden,
                tools: vec![
                    LineTool::new(if thing.is_hidden { Icon::EYE_OFF } else { Icon::EYE }, "Hide or show it").on(thing.is_hidden),
                    LineTool::new(Icon::LOCK, "Let the pointer go through it").on(thing.is_locked),
                ],
                ..ListLine::default()
            })
            .collect();
        let shown = self.shown().map(|thing| &thing.name);
        let chosen = self.things.iter().position(|thing| Some(&thing.name) == shown);
        parts.list(LIST, Rows::new(Rc::new(lines)).chosen(chosen).several());
    }

    fn values(&self) -> Page {
        let Some(thing) = self.shown() else {
            return Page { id: "nothing".to_owned(), title: "Nothing Is Chosen".to_owned(), ..Page::default() };
        };
        let mut blocks = Vec::new();
        let place = [("x", "X", thing.area.x), ("y", "Y", thing.area.y), ("wide", "Width", thing.area.width), ("deep", "Depth", thing.area.height)];
        let place = place.map(|(id, name, value)| PageRow::new(id, name, number(value, [0.0, ROOM.x], units::Unit::new("cm"), false)));
        self.fold(&mut blocks, "place", "Place", place.into());
        let color = Holds::Color {
            color: thing.color,
            usual: String::new(),
            has_opacity: true,
            offers: Vec::new(),
            title: String::new(),
        };
        let look = vec![
            PageRow::new("color", "Color", color).tipped("How it is drawn on the plan"),
            PageRow::new("opacity", "Opacity", number(thing.color.a, [0.0, 1.0], units::Unit::PERCENT, true)),
        ];
        self.fold(&mut blocks, "look", "Look", look);
        Page { id: thing.name.clone(), title: thing.name.clone(), says: thing.kind.to_owned(), blocks, ..Page::default() }
    }

    fn fold(&self, blocks: &mut Vec<Block>, id: &str, title: &str, rows: Vec<PageRow>) {
        let is_open = !self.closed.iter().any(|closed| closed == id);
        blocks.push(Block::Fold { id: id.to_owned(), title: title.to_owned(), note: String::new(), is_open });
        if is_open {
            blocks.extend(rows.into_iter().map(Block::Row));
        }
    }

    fn board(&self) -> BoardPage {
        let parts = self.things.iter().map(|thing| BoardPart {
            id: thing.name.clone(),
            area: thing.area,
            kind: thing.kind.to_owned(),
            text: thing.name.clone(),
            fill: Some(thing.color),
            is_hidden: thing.is_hidden,
            is_locked: thing.is_locked,
            ..BoardPart::default()
        });
        BoardPage {
            id: "room".to_owned(),
            size: ROOM,
            parts: parts.collect(),
            chosen: self.chosen.clone(),
            ground: BoardGround::Dark,
            grid: self.has_grid.then_some(20.0),
            snaps: true,
            ..BoardPage::default()
        }
    }

    fn board_said(&mut self, event: BoardEvent) {
        match event {
            BoardEvent::Chose(names) => self.chosen = names,
            BoardEvent::Moved { ids, by } => {
                for thing in self.things.iter_mut().filter(|thing| ids.contains(&thing.name)) {
                    thing.area.x = tenths(thing.area.x + by.x);
                    thing.area.y = tenths(thing.area.y + by.y);
                }
            }
            BoardEvent::Sized { id, area } => {
                self.things.iter_mut().filter(|thing| thing.name == id).for_each(|thing| thing.area = area);
            }
            BoardEvent::Refused(why) => self.refused = why,
            BoardEvent::Opened(_) => self.asks.keyboard(VALUES),
        }
    }

    fn values_said(&mut self, event: DetailsEvent) {
        match event {
            DetailsEvent::Pressed(id) => {
                let had = self.closed.len();
                self.closed.retain(|closed| *closed != id);
                if self.closed.len() == had {
                    self.closed.push(id);
                }
            }
            DetailsEvent::Number(id, value) => {
                let value = value as f32;
                self.change(|thing| match id.as_str() {
                    "x" => thing.area.x = value,
                    "y" => thing.area.y = value,
                    "wide" => thing.area.width = value.max(1.0),
                    "deep" => thing.area.height = value.max(1.0),
                    _ => thing.color.a = value,
                });
            }
            DetailsEvent::Colored(_, color) => self.change(|thing| thing.color = color),
            _ => {}
        }
    }
}

fn number(value: f32, range: [f32; 2], unit: units::Unit, has_slider: bool) -> Holds {
    Holds::Number { value: f64::from(value), range: range.map(f64::from), step: 0.0, unit, has_slider, is_whole: false }
}

impl ViewModel for Room {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        let mut tools = Vec::new();
        if self.is_narrow {
            let list = Tool::new("list", "").with_icon(Some(Icon::LIST)).with_tip("Show what is in the room");
            tools.push(list.chosen(self.open == Some(Side::Left)));
        }
        tools.extend([
            Tool::switch("grid", "Grid", self.has_grid),
            Tool::new("fit", "Show All").with_tip("All of the room in sight").at_end(),
        ]);
        if self.is_narrow {
            let values = Tool::new("values", "").with_icon(Some(Icon::GEAR)).with_tip("Show the values of what is chosen");
            tools.push(values.chosen(self.open == Some(Side::Right)));
        }
        parts.tools("bar", tools);
        parts.below();
        if !self.is_narrow {
            self.list(parts);
            parts.beside(COLUMNS[0]);
        }
        let page = self.board();
        parts.own(BOARD, None, || Board::new(self.link.clone()), |board| board.show(page));
        match self.open {
            _ if !self.is_narrow => {
                parts.aside(COLUMNS[1]);
                parts.details(VALUES, self.values());
            }
            Some(side @ Side::Left) => {
                parts.over("over", side, COLUMNS[0]);
                self.list(parts);
            }
            Some(side @ Side::Right) => {
                parts.over("over", side, COLUMNS[1]);
                parts.details(VALUES, self.values());
            }
            None => {}
        }
        let (says, tone) = match (self.refused.is_empty(), self.chosen.len()) {
            (false, _) => (self.refused.clone(), Tone::Warning),
            (_, 0) => ("Nothing is chosen".to_owned(), Tone::Neutral),
            (_, 1) => ("1 thing is chosen".to_owned(), Tone::Neutral),
            (_, count) => (format!("{count} things are chosen"), Tone::Neutral),
        };
        parts.status("foot", says, tone, Vec::new());
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        if !matches!(said, Said::Own(_)) {
            self.refused.clear();
        }
        match (part, said) {
            (_, Said::Pressed(id)) => match id.as_str() {
                "grid" => self.has_grid ^= true,
                "fit" => self.link.fit(),
                "list" => self.open = if self.open == Some(Side::Left) { None } else { Some(Side::Left) },
                _ => self.open = if self.open == Some(Side::Right) { None } else { Some(Side::Right) },
            },
            (_, Said::Beside) => self.open = None,
            (BOARD, Said::Own(_)) => {
                for event in self.link.take() {
                    if !matches!(event, BoardEvent::Refused(_)) {
                        self.refused.clear();
                    }
                    self.board_said(event);
                }
            }
            (_, Said::Details(event)) => self.values_said(event),
            (LIST, Said::Chose(at)) => {
                self.chosen = at.and_then(|at| self.things.get(at)).map(|thing| thing.name.clone()).into_iter().collect();
            }
            (LIST, Said::Took(at, Taken::Also)) => {
                if let Some(name) = self.things.get(at).map(|thing| thing.name.clone()) {
                    let had = self.chosen.len();
                    self.chosen.retain(|chosen| *chosen != name);
                    if self.chosen.len() == had {
                        self.chosen.push(name);
                    }
                }
            }
            (LIST, Said::Tool(at, which)) => {
                if let Some(thing) = self.things.get_mut(at) {
                    let of = if which == 0 { &mut thing.is_hidden } else { &mut thing.is_locked };
                    *of = !*of;
                }
            }
            (LIST, Said::Lifted(at)) => self.carried = Some(at),
            (LIST, Said::Dropped { lands, .. }) => {
                let to = match lands {
                    Landing::Before(at) => Some(at),
                    Landing::After(at) => Some(at + 1),
                    _ => None,
                };
                if let Some((from, to)) = self.carried.take().zip(to) {
                    let thing = self.things.remove(from);
                    self.things.insert(if to > from { to - 1 } else { to }, thing);
                }
            }
            _ => {}
        }
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }

    fn carries(&self, list: &'static str, at: usize) -> Option<String> {
        (list == LIST).then(|| self.things.get(at).map(|thing| thing.name.clone())).flatten()
    }

    fn lands_at(&self, _list: &'static str, over: Option<(usize, f32)>, _copies: bool) -> Option<Landing> {
        let (line, down) = over?;
        Some(if down < 0.5 { Landing::Before(line) } else { Landing::After(line) })
    }

    fn sized(&mut self, size: Vec2) -> bool {
        let is_narrow = size.x < NARROW;
        let is_other = is_narrow != self.is_narrow;
        if is_other {
            (self.is_narrow, self.open) = (is_narrow, None);
        }
        is_other
    }
}

pub struct ToolCanvas {
    ui: Ui,
    view: WidgetId,
}

impl ToolCanvas {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let view = ui.add(View::of(Room::new()));
        ui.set_focus(Some(view));
        Self { ui, view }
    }
}

impl GalleryScene for ToolCanvas {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let (edge, room) = (24.0, ctx.viewport);
        let place = Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(edge, 64.0),
            size: vec2((room.width - edge * 2.0).max(200.0), (room.height - 64.0 - 72.0).max(200.0)),
            ..Style::default()
        };
        self.ui.set_style(self.view, place);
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
        [("Tab", "the next part"), ("Arrow keys", "move what is chosen, with Shift further"), ("Ctrl+wheel", "larger and smaller")]
            .into_iter()
            .map(|(input, action)| Control { input, action })
            .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
