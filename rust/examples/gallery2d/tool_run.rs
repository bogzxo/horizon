//! What a debugger is made of (`tool-run`): tests with a reason below the one that failed, code with the values of a run over it, and
//! the time of that run.
//!
//! The ball in the code was thrown up and falls. Drag the hand below, and the values over the code are those of that moment. A press
//! on `vy` asks why it is what it is. The tests can be put into another order with the pointer or with Alt+Up and Alt+Down.

use std::rc::Rc;

use horizon::input::Modifiers;
use horizon::prelude::*;
use horizon_text::TextPosition;
use horizon_ui::controls::{Share, ShareBar, Tool};
use horizon_ui::editor::CodeEditor;
use horizon_ui::lists::{BelowText, Landing, LineBelow, LineSign, ListLine};
use horizon_ui::look::{Family, Icon, Ink, Variant};
use horizon_ui::over_code::{
    CodeAnswer, CodeAsk, CodeLayer, CodeSign, CodeSpot, OverCode, Statement,
};
use horizon_ui::prelude::*;
use horizon_ui::theme::Tone;
use horizon_ui::time_graph::{
    TimeAsk, TimeFace, TimeGraph, TimeLine, TimeMark, TimeModel, TimePanel, TimePin,
};
use horizon_ui::value_tip::{TipAsk, TipModel, TipValue, ValueTip};
use horizon_ui::view::{Asks, Parts, Rows, Said, Spot, View, ViewModel};

use crate::{Control, GalleryScene};

const CODE: &str = "\
behaviour Ball for prefabs.ball {
    var height: f32 = 4;
    var vy: f32 = 0;

    on fixed_tick(dt) {
        this.vy -= 9.8 * dt;
        this.height += this.vy * dt;
        if (this.height < 0) {
            this.height = 0;
            this.vy = 7.0;
        }
    }
}
";
/// Where the names stand that something is known about, by line and column.
const HEIGHT: (usize, usize) = (1, 8);
const SPEED: (usize, usize) = (9, 17);
/// The end of its line.
const END: (usize, usize) = (9, 26);
const TICKS: usize = 600;

/// Height and speed of the ball at every tick, and the ticks at which it touched the ground.
fn thrown() -> (Vec<[f32; 2]>, Vec<usize>) {
    let (mut height, mut vy) = (4.0_f32, 0.0_f32);
    let mut touched = Vec::new();
    let ticks = (0..=TICKS).map(|tick| {
        vy -= 9.8 / 60.0;
        height += vy / 60.0;
        if height < 0.0 {
            (height, vy) = (0.0, 7.0);
            touched.push(tick);
        }
        [height, vy]
    });
    let ticks = ticks.collect();
    (ticks, touched)
}

// --- The tests ---

struct Checks {
    /// The names, and why one failed.
    tests: Vec<(&'static str, Option<&'static str>)>,
    chosen: Option<usize>,
    /// The one that goes with the pointer.
    lifted: Option<usize>,
    done: String,
    asks: Asks,
}

impl Checks {
    fn new() -> Self {
        Self {
            tests: vec![
                ("the ball falls", None),
                ("the ball comes back up", None),
                (
                    "the ball rests in the end",
                    Some("vy is 7, not 0, after 600 ticks"),
                ),
                ("a throw goes up first", None),
            ],
            chosen: Some(2),
            lifted: None,
            done: String::new(),
            asks: Asks::default(),
        }
    }

    fn put(&mut self, from: usize, to: usize) {
        let test = self.tests.remove(from);
        let to = to.min(self.tests.len());
        self.tests.insert(to, test);
        self.chosen = Some(to);
    }
}

impl ViewModel for Checks {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        let run = Tool::new("run", "Run All").with_variant(Variant::Secondary);
        parts.head("head", "Tests", vec![run]);
        let failed = self.tests.iter().filter(|(_, why)| why.is_some()).count();
        let passed = self.tests.len() - failed;
        parts.shares(
            "shares",
            ShareBar {
                shares: vec![
                    Share::new(passed as f32, Tone::Success, format!("{passed} passed")),
                    Share::new(failed as f32, Tone::Danger, format!("{failed} failed")),
                ],
                whole: self.tests.len() as f32,
                notes: vec!["in 0.4 s".to_owned()],
            },
        );
        let lines = self.tests.iter().map(|(name, why)| {
            let (icon, tone, says) = match why {
                None => (Icon::CHECK, Tone::Success, "12 ms"),
                Some(_) => (Icon::CLOSE, Tone::Danger, "failed"),
            };
            ListLine {
                name: (*name).to_owned(),
                sign: Some(LineSign::Icon(icon, Ink::Tone(tone))),
                says: vec![(says.to_owned(), Tone::Neutral)],
                ..ListLine::default()
            }
        });
        let why = self.chosen.and_then(|at| self.tests.get(at)?.1);
        let below = why.map(|why| LineBelow {
            texts: vec![
                BelowText::new(why, Some(Tone::Danger)),
                BelowText::link("Ball.hor, line 10"),
            ],
            tools: vec![
                Tool::new("debug", "Debug").with_variant(Variant::Secondary),
                Tool::new("again", "Rerun").with_variant(Variant::Ghost),
            ],
            ..LineBelow::default()
        });
        let lines: Vec<ListLine> = lines.collect();
        parts.list(
            "tests",
            Rows::new(Rc::new(lines)).chosen(self.chosen).below(below),
        );
        if !self.done.is_empty() {
            parts.words("done", self.done.clone(), Tone::Neutral);
        }
    }

    fn heard(&mut self, _part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match said {
            Said::Chose(at) => self.chosen = at,
            Said::Lifted(at) => self.lifted = Some(at),
            Said::Dropped { over, .. } => {
                if let Some(from) = self.lifted.take() {
                    self.put(from, over.unwrap_or(self.tests.len()));
                }
            }
            Said::Linked(_) => self.done = "Went to Ball.hor, line 10".to_owned(),
            Said::Pressed(id) => self.done = format!("Pressed {id}"),
            _ => {}
        }
    }

    fn carries(&self, _list: &'static str, line: usize) -> Option<String> {
        Some(self.tests.get(line)?.0.to_owned())
    }

    fn lands(&self, _list: &'static str, over: Option<usize>, _copies: bool) -> Option<Landing> {
        Some(over.map_or(Landing::All, Landing::Line))
    }

    fn key(&mut self, _spot: Spot, key: Key, mods: Modifiers, _ctx: &mut EventCtx) -> bool {
        let Some(at) = self.chosen.filter(|_| mods.alt) else {
            return false;
        };
        match key {
            Key::Up if at > 0 => self.put(at, at - 1),
            Key::Down if at + 1 < self.tests.len() => self.put(at, at + 1),
            _ => return false,
        }
        true
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }
}

// --- What lies over the code ---

#[derive(Default)]
struct Why {
    spots: Vec<CodeSpot>,
    signs: Vec<CodeSign>,
    answer: Option<CodeAnswer>,
    is_open: bool,
}

impl OverCode for Why {
    fn spots(&self) -> &[CodeSpot] {
        &self.spots
    }

    fn signs(&self) -> &[CodeSign] {
        &self.signs
    }

    fn answer(&self) -> Option<&CodeAnswer> {
        self.answer.as_ref().filter(|_| self.is_open)
    }

    fn anchor(&self) -> Vec2 {
        let spot = self.spots.first();
        spot.map_or(Vec2::ZERO, |spot| vec2(spot.area.x, spot.area.bottom()))
    }

    fn asked(&mut self, what: CodeAsk) {
        self.is_open = matches!(what, CodeAsk::Spot(_) | CodeAsk::Button(_));
    }
}

#[derive(Default)]
struct Ball {
    word: Rect,
    now: [f32; 2],
    is_open: bool,
    root: Option<TipValue>,
    rows: Vec<TipValue>,
    tools: Vec<Tool>,
}

impl Ball {
    fn show(&mut self, word: Rect, now: [f32; 2]) {
        (self.word, self.now) = (word, now);
        let value = |id, name: &str, value: String, depth| TipValue {
            id,
            name: name.to_owned(),
            draft: Some(value.clone()),
            value,
            kind: "f32".to_owned(),
            depth,
            ..TipValue::default()
        };
        self.root = Some(value(1, "height", format!("{:.2}", now[0]), 0));
        let highest = format!("{:.2}", now[0] + now[1].max(0.0).powi(2) / 19.6);
        self.rows = vec![TipValue {
            has_more: true,
            is_open: self.is_open,
            draft: None,
            kind: "Ball".to_owned(),
            ..value(2, "self", String::new(), 0)
        }];
        if self.is_open {
            let speed = value(3, "vy", format!("{:.2}", now[1]), 1);
            self.rows.push(TipValue {
                has_changed: true,
                ..speed
            });
            self.rows.push(value(4, "highest", highest, 1));
        }
    }
}

impl TipModel for Ball {
    fn word(&self) -> Rect {
        self.word
    }

    fn root(&self) -> Option<&TipValue> {
        self.root.as_ref()
    }

    fn rows(&self) -> &[TipValue] {
        &self.rows
    }

    fn tools(&self) -> &[Tool] {
        &self.tools
    }

    fn asked(&mut self, what: TipAsk) {
        if let TipAsk::Open(2) = what {
            self.is_open ^= true;
            self.show(self.word, self.now);
        }
    }
}

// --- The time ---

struct Travel {
    graph: TimeGraph,
    is_pinned: bool,
}

impl Travel {
    fn new(ticks: &[[f32; 2]], touched: &[usize]) -> Self {
        let mut travel = Self {
            graph: TimeGraph::new("tick", 60.0),
            is_pinned: true,
        };
        let marks = touched.iter().map(|&tick| TimeMark {
            at: tick as f64,
            ink: Ink::Tone(Tone::Danger),
            says: "It touched the ground".to_owned(),
            is_line: false,
        });
        travel.graph.set_marks(marks.collect());
        travel.graph.set_time(0.0, TICKS as f64, 200.0);
        travel.draw(ticks);
        travel
    }

    fn draw(&mut self, ticks: &[[f32; 2]]) {
        let points = ticks.iter().enumerate();
        let line = TimeLine {
            name: "height".to_owned(),
            ink: Ink::Kind(Family::Script),
            points: points.map(|(tick, now)| (tick as f64, now[0])).collect(),
        };
        self.graph.set_lines(vec![line]);
    }
}

impl TimeModel for Travel {
    fn graph(&self) -> &TimeGraph {
        &self.graph
    }

    fn graph_mut(&mut self) -> &mut TimeGraph {
        &mut self.graph
    }

    fn face(&self) -> TimeFace {
        let pin = TimePin {
            name: "height".to_owned(),
            says: String::new(),
            ink: Ink::Kind(Family::Script),
        };
        TimeFace {
            title: "Time Travel".to_owned(),
            says: vec![
                (
                    format!("tick {} of {TICKS}", self.graph.at()),
                    Tone::Neutral,
                ),
                ("the program is paused".to_owned(), Tone::Warning),
            ],
            pins: if self.is_pinned {
                vec![pin]
            } else {
                Vec::new()
            },
            counts: vec!["touched the ground 8 times".to_owned()],
            step: "tick".to_owned(),
            comes_back: "Escape shows it again".to_owned(),
        }
    }

    fn can_go(&self) -> bool {
        true
    }

    fn asked(&mut self, what: TimeAsk) {
        match what {
            TimeAsk::Go(at) => self.graph.set_time(0.0, TICKS as f64, at),
            TimeAsk::Unpin(_) => {
                self.graph.set_lines(Vec::new());
                self.is_pinned = false;
            }
            TimeAsk::Close => {}
        }
    }
}

pub struct ToolRun {
    ui: Ui,
    ticks: Vec<[f32; 2]>,
    tests: WidgetId,
    code: WidgetId,
    why: WidgetId,
    ball: WidgetId,
    time: WidgetId,
}

impl ToolRun {
    pub fn new() -> Self {
        let (ticks, touched) = thrown();
        let mut code = CodeEditor::new(CODE);
        code.set_file_path("Ball.hor");
        code.read_only = true;
        code.set_execution_line(Some(SPEED.0 as u32));
        let ball = Ball {
            is_open: true,
            tools: vec![
                Tool::new("watch", "")
                    .with_icon(Some(Icon::ADD))
                    .with_tip("Watch It"),
            ],
            ..Ball::default()
        };
        let why = Why {
            is_open: true,
            ..Why::default()
        };
        let mut ui = Ui::new();
        let tests = ui.add(View::of(Checks::new()));
        let code = ui.add(code);
        ui.set_font(code, Some(Font::mono()));
        let why = ui.add(CodeLayer::of(why, Font::mono()));
        let ball = ui.add(ValueTip::of(ball));
        let time = ui.add(TimePanel::of(Travel::new(&ticks, &touched)));
        ui.set_focus(Some(tests));
        Self {
            ui,
            ticks,
            tests,
            code,
            why,
            ball,
            time,
        }
    }

    /// Where a name in the code is on the screen.
    fn word(&self, (line, column): (usize, usize), name: &str) -> Option<Rect> {
        let code = self.ui.get::<CodeEditor>(self.code)?;
        let begin = code.place_of(TextPosition::new(line, column))?;
        let end = code.place_of(TextPosition::new(line, column + name.len()))?;
        Some(Rect::new(begin.x, begin.y, end.x - begin.x, begin.height))
    }

    /// Gives what lies over the code the values of the moment that the hand is at.
    fn follow(&mut self) {
        let time = self.ui.get::<TimePanel<Travel>>(self.time);
        let tick = time.map_or(0, |time| time.graph.at() as usize).min(TICKS);
        let now = self.ticks[tick];
        let (height, speed) = (self.word(HEIGHT, "height"), self.word(SPEED, "vy"));
        let end = self.word(END, "");
        if let (Some(word), Some(ball)) = (height, self.ui.get_mut::<ValueTip<Ball>>(self.ball)) {
            ball.show(word, now);
        }
        let Some(why) = self.ui.get_mut::<CodeLayer<Why>>(self.why) else {
            return;
        };
        let spot = |area| CodeSpot {
            area,
            tip: "Why is vy what it is?".to_owned(),
        };
        why.spots = speed.map(spot).into_iter().collect();
        let sign = |end: Rect| CodeSign {
            at: vec2(end.x + 16.0, end.center().y),
            icon: Icon::CLOCK,
            tone: Tone::Info,
        };
        why.signs = end.map(sign).into_iter().collect();
        why.answer = Some(CodeAnswer {
            title: format!("vy is {:.2} at tick {tick}", now[1]),
            place: "Ball.hor, line 10".to_owned(),
            statement: Some(Statement {
                code: "this.vy = 7.0;".to_owned(),
                value: "7".to_owned(),
                tip: "Go to this line".to_owned(),
                ..Statement::default()
            }),
            buttons: vec![
                (
                    Tool::new("go", "Go There").with_variant(Variant::Secondary),
                    Some(Key::Enter),
                ),
                (
                    Tool::new("earlier", "Previous Write").with_variant(Variant::Ghost),
                    Some(Key::Left),
                ),
            ],
            foot: "thrown up from the ground".to_owned(),
            ..CodeAnswer::default()
        });
    }
}

impl GalleryScene for ToolRun {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let (edge, room) = (24.0, ctx.viewport);
        let time = self.ui.get::<TimePanel<Travel>>(self.time);
        let low = time.map_or(0.0, |time| time.whole());
        let high = (room.height - 64.0 - 72.0 - edge - low).max(200.0);
        let left = 380.0_f32.min(room.width * 0.4);
        let beside = Rect::new(
            edge * 2.0 + left,
            64.0,
            (room.width - left - edge * 3.0).max(200.0),
            high,
        );
        let below = Rect::new(edge, 64.0 + high + edge, room.width - edge * 2.0, low);
        for (id, area) in [
            (self.tests, Rect::new(edge, 64.0, left, high)),
            (self.code, beside),
            (self.why, beside),
            (self.ball, beside),
            (self.time, below),
        ] {
            let place = Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: area.min(),
                size: area.size(),
                ..Style::default()
            };
            self.ui.set_style(id, place);
        }
        self.follow();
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
            ("Tab", "the next part"),
            ("Right / Escape", "into the reason below a test and back"),
            ("Alt+Up / Alt+Down", "another order"),
            ("Drag the hand", "another moment"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
