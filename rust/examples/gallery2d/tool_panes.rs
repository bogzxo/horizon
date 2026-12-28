//! A control with parts that are controls themselves, the way the window of an editor is made (`tool-panes`).
//!
//! The night sky in the middle is drawn by its own control. The list of stars at the left is a `UiPane` in it, with a keyboard,
//! menus and help of its own, and it is only drawn again when something in it changed. A star is dragged out of the list into the
//! sky, and within the list to another place. Tab goes from the list to the sky, where the arrow keys move the chosen star.

use std::rc::Rc;

use horizon::prelude::*;
use horizon_ui::accessibility::{AccessNode, Role};
use horizon_ui::lists::{Landing, LineSign, LineValue, ListLine};
use horizon_ui::look::{Icon, Ink, line, space, text};
use horizon_ui::menus::MenuEntries;
use horizon_ui::pane::{Panes, UiPane};
use horizon_ui::prelude::*;
use horizon_ui::theme::Tone;
use horizon_ui::view::{Asks, Parts, Rows, Said, View, ViewModel};

use crate::{Control, GalleryScene};

const LIST: &str = "stars";
/// The width of the list.
const WIDE: f32 = 260.0;
/// How far an arrow key moves a star, as a part of the sky.
const STEP: f32 = 0.01;

struct Star {
    name: &'static str,
    /// From 0 to 1 in both directions, and `None` for one that isn't in the sky yet.
    at: Option<Vec2>,
    size: f32,
}

/// The stars, and which one is chosen. The list and the sky both show them.
struct Stars {
    all: Vec<Star>,
    chosen: Option<usize>,
    asks: Asks,
    /// Where one was let go outside of the list.
    let_go: Option<(usize, Vec2)>,
    lifted: usize,
}

impl Stars {
    fn new() -> Self {
        let star = |(name, at, size): (&'static str, Option<(f32, f32)>, f32)| Star { name, at: at.map(Vec2::from), size };
        let all = [
            ("Betelgeuse", Some((0.40, 0.24)), 7.0),
            ("Bellatrix", Some((0.61, 0.27)), 5.0),
            ("Alnitak", Some((0.47, 0.51)), 5.0),
            ("Alnilam", Some((0.505, 0.485)), 5.0),
            ("Mintaka", Some((0.54, 0.46)), 5.0),
            ("Saiph", Some((0.44, 0.77)), 5.0),
            ("Rigel", None, 8.0),
        ];
        Self { all: all.map(star).into(), chosen: Some(6), asks: Asks::default(), let_go: None, lifted: 0 }
    }

    fn line(star: &Star) -> ListLine {
        let place = star.at.map_or_else(|| "not in the sky".to_owned(), |at| format!("{:.0}, {:.0}", at.x * 100.0, at.y * 100.0));
        ListLine {
            sign: Some(LineSign::Icon(Icon::RING, if star.at.is_some() { Ink::Tone(Tone::Accent) } else { Ink::Tone(Tone::Neutral) })),
            name: star.name.to_owned(),
            value: Some(LineValue { tone: Some(Tone::Neutral), ..LineValue::new(place) }),
            ..ListLine::default()
        }
    }
}

impl ViewModel for Stars {
    type Pick = usize;

    fn build(&self, parts: &mut Parts) {
        parts.head("head", "Stars", Vec::new());
        parts.list(LIST, Rows::new(Rc::new(self.all.iter().map(Self::line).collect::<Vec<_>>())).chosen(self.chosen));
    }

    fn heard(&mut self, _part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match said {
            Said::Chose(chosen) => self.chosen = chosen,
            Said::Lifted(line) => self.lifted = line,
            Said::Dropped { lands, .. } => {
                let star = self.all.remove(self.lifted);
                let to = match lands {
                    Landing::Before(line) | Landing::Line(line) => line,
                    Landing::After(line) => line + 1,
                    Landing::All => self.all.len() + 1,
                };
                let to = (to - usize::from(to > self.lifted)).min(self.all.len());
                self.all.insert(to, star);
                self.chosen = Some(to);
            }
            Said::DroppedOutside(point, _) => self.let_go = Some((self.lifted, point)),
            _ => {}
        }
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }

    fn carries(&self, _list: &'static str, line: usize) -> Option<String> {
        self.all.get(line).map(|star| star.name.to_owned())
    }

    fn lands_at(&self, _list: &'static str, over: Option<(usize, f32)>, _copies: bool) -> Option<Landing> {
        Some(match over? {
            (line, down) if down < 0.5 => Landing::Before(line),
            (line, _) => Landing::After(line),
        })
    }

    fn menu(&self, part: &'static str, at: Option<usize>) -> MenuEntries<usize> {
        let mut menu = MenuEntries::new();
        if let Some(at) = at.filter(|at| part == LIST && self.all[*at].at.is_some()) {
            menu.add("Take out of the Sky", at);
        }
        menu
    }

    fn picked(&mut self, star: usize, _ctx: &mut EventCtx) {
        self.all[star].at = None;
    }

    fn tip(&self, _list: &'static str, _line: usize) -> Option<String> {
        Some("Drag it into the sky".to_owned())
    }
}

/// The sky with the list beside it.
struct Sky {
    list: UiPane<View<Stars>>,
    panes: Panes,
}

impl Sky {
    fn rooms(bounds: Rect) -> (Rect, Rect) {
        let list = Rect::new(bounds.x, bounds.y, WIDE.min(bounds.width * 0.5), bounds.height);
        (list, Rect::new(list.right(), bounds.y, bounds.width - list.width, bounds.height))
    }

    fn share(sky: Rect, point: Vec2) -> Vec2 {
        ((point - sky.min()) / sky.size().max(Vec2::ONE)).clamp(Vec2::ZERO, Vec2::ONE)
    }

    /// Moves the chosen star with the keyboard.
    fn step(&mut self, by: Vec2) -> bool {
        let is_there = |stars: &Stars| stars.chosen.is_some_and(|star| stars.all[star].at.is_some());
        if !is_there(&self.list.get()) {
            return false;
        }
        let stars = &mut **self.list.get_mut();
        let at = stars.chosen.and_then(|star| stars.all[star].at.as_mut()).expect("it is in the sky");
        *at = (*at + by * STEP).clamp(Vec2::ZERO, Vec2::ONE);
        true
    }
}

impl Widget for Sky {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        true
    }

    fn wants_tab(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.panes.cursor(&[&self.list])
    }

    fn tooltip_at(&self, _bounds: Rect, point: Vec2) -> Option<String> {
        self.panes.tooltip_at(point, &[&self.list])
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let stars = self.list.get();
        let sky = Self::rooms(bounds).1;
        let shown = stars.all.iter().filter_map(|star| {
            let middle = sky.min() + star.at? * sky.size();
            Some(AccessNode::new(Role::Image, star.name, Rect::from_center_size(middle, Vec2::splat(star.size * 2.0))))
        });
        let sky = AccessNode::new(Role::Canvas, "Sky", sky).with_children(shown);
        let list = AccessNode::new(Role::Group, "Stars", self.list.area()).with_children(self.list.access_nodes());
        Some(AccessNode::new(Role::Group, "Night", bounds).with_children([list, sky]))
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.list.place(Self::rooms(ctx.bounds).0);
        self.panes.tick(ctx, dt, &mut [&mut self.list]);
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (list, sky) = Self::rooms(ctx.bounds);
        let t = ctx.theme;
        ctx.canvas.fill_rect(sky, t.field());
        {
            let stars = self.list.get();
            for (number, star) in stars.all.iter().enumerate() {
                let Some(at) = star.at else { continue };
                let middle = sky.min() + at * sky.size();
                ctx.canvas.rounded_rect(Rect::from_center_size(middle, Vec2::splat(star.size * 2.0)), star.size, t.text);
                if stars.chosen == Some(number) {
                    let around = Rect::from_center_size(middle, Vec2::splat(star.size * 2.0 + space::EDGE));
                    ctx.canvas.stroke_rect(around, around.width * 0.5, line::MARK, t.accent);
                }
                ctx.canvas.text(ctx.font, star.name, middle + vec2(star.size + space::NEAR, -space::NEAR), text::SMALL, t.muted);
            }
            // What is dragged out of the list shows where it would be.
            if let Some(held) = stars.held().filter(|held| sky.contains(held.at)) {
                let size = stars.all[held.line].size;
                let place = Rect::from_center_size(held.at, Vec2::splat(size * 2.0));
                ctx.canvas.rounded_rect(place, size, t.accent.with_alpha(0.6));
            }
        }
        self.list.place(list);
        self.panes.paint(ctx, &[&self.list]);
        ctx.canvas.fill_rect(Rect::new(list.right() - line::THIN, list.y, line::THIN, list.height), t.line());
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let (list, sky) = Self::rooms(ctx.bounds);
        self.list.place(list);
        let had = self.panes.event(ctx, event, &mut [&mut self.list]);
        let let_go = self.list.get().let_go;
        if let Some((star, point)) = let_go {
            let stars = &mut **self.list.get_mut();
            stars.let_go = None;
            if sky.contains(point) {
                stars.all[star].at = Some(Self::share(sky, point));
                stars.chosen = Some(star);
            }
            ctx.redraw();
        }
        if had.is_some() {
            return;
        }
        let InputEvent::Key { key, down: true, .. } = &event.event else { return };
        let is_done = match key {
            Key::Tab => {
                // From the list to the sky and back.
                let to = if self.panes.keyboard().is_some() { None } else { Some(0) };
                self.panes.go(ctx, to, &mut [&mut self.list]);
                true
            }
            Key::Left => self.step(vec2(-1.0, 0.0)),
            Key::Right => self.step(vec2(1.0, 0.0)),
            Key::Up => self.step(vec2(0.0, -1.0)),
            Key::Down => self.step(vec2(0.0, 1.0)),
            _ => false,
        };
        if is_done {
            ctx.redraw();
            ctx.consume();
        }
    }
}

pub struct ToolPanes {
    ui: Ui,
    sky: WidgetId,
}

impl ToolPanes {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let sky = ui.add(Sky { list: UiPane::new(View::of(Stars::new())), panes: Panes::new() });
        ui.set_focus(Some(sky));
        Self { ui, sky }
    }
}

impl GalleryScene for ToolPanes {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let (edge, room) = (24.0, ctx.viewport);
        let place = Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(edge, 64.0),
            size: vec2(room.width - edge * 2.0, (room.height - 64.0 - 72.0).max(160.0)),
            ..Style::default()
        };
        self.ui.set_style(self.sky, place);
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
            ("Drag", "a star into the sky, or to another line"),
            ("Tab", "from the list to the sky"),
            ("Arrow keys", "another star, or its place in the sky"),
            ("Right click", "takes a star out of the sky"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
