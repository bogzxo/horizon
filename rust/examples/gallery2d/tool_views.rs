//! The views that a tool is made of, such as an editor or a program that shows what a game logs (`tool-views`).
//!
//! At the left a list of a hundred thousand names behind a filter, which makes only the lines that are in sight. In the middle a
//! line of each kind that a list can have, and at the right what is written and sent off, with a graph beside its list. Everything
//! can be done with the keyboard alone: Tab goes from part to part, the arrow keys from line to line, Left and Right open and
//! close, Space switches a point, and Up at the beginning of the message brings back the one before. In the lower right corner are
//! the axes of a viewport, and a press on one of their ends looks from there.

#[path = "tool_views/changes.rs"]
mod changes;

use std::rc::Rc;

use horizon::prelude::*;
use horizon_ui::controls::Tool;
use horizon_ui::lists::{
    LineNumber, LinePart, LineSign, LineSource, LineTool, LineValue, ListLine,
};
use horizon_ui::look::{Family, Icon, Ink, Variant, files};
use horizon_ui::prelude::*;
use horizon_ui::theme::Tone;
use horizon_ui::view::{Asks, Field, Parts, Rows, Said, View, ViewModel};
use horizon_ui::view_axes::{self, ViewAxes};

use crate::{Control, GalleryScene};
use changes::Changes;

const MANY: usize = 100_000;
const FIRST: [&str; 8] = [
    "Gate", "Player", "Bush", "Lamp", "River", "Crate", "Wheel", "Cloud",
];
const LAST: [&str; 6] = [
    "Controller",
    "Spawner",
    "Sound",
    "Shader",
    "Settings",
    "Test",
];

/// The files that go with the filter, by their numbers. Each is made when it is seen.
struct Files(Vec<u32>);

fn name_of(number: u32) -> String {
    let at = number as usize;
    format!(
        "{}{}{number}.hor",
        FIRST[at % FIRST.len()],
        LAST[at / FIRST.len() % LAST.len()]
    )
}

impl LineSource for Files {
    fn count(&self) -> usize {
        self.0.len()
    }

    fn line(&self, at: usize) -> ListLine {
        let name = name_of(self.0[at]);
        ListLine {
            sign: Some(LineSign::File(
                files::kind_of(std::path::Path::new(&name)).0,
            )),
            note: format!("folder {}", self.0[at] / 100),
            tools: vec![LineTool::new(Icon::OPEN, "Open Beside")],
            name,
            ..ListLine::default()
        }
    }

    fn is_head(&self, _at: usize) -> bool {
        false
    }

    fn parent(&self, _at: usize) -> Option<usize> {
        None
    }
}

struct Search {
    files: Rc<Files>,
    filter: String,
    has_case: bool,
    chosen: Option<usize>,
    /// What was done last.
    done: String,
    asks: Asks,
}

impl Search {
    fn new() -> Self {
        let mut search = Self {
            files: Rc::new(Files(Vec::new())),
            filter: String::new(),
            has_case: false,
            chosen: None,
            done: String::new(),
            asks: Asks::default(),
        };
        search.filter();
        search
    }

    fn filter(&mut self) {
        let wanted = if self.has_case {
            self.filter.clone()
        } else {
            self.filter.to_lowercase()
        };
        let goes = |number: &u32| {
            let name = name_of(*number);
            if self.has_case {
                name.contains(&wanted)
            } else {
                name.to_lowercase().contains(&wanted)
            }
        };
        self.files = Rc::new(Files((0..MANY as u32).filter(goes).collect()));
        self.chosen = None;
        self.asks.top("files");
    }
}

impl ViewModel for Search {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        let clear = Tool::new("clear", "")
            .with_icon(Some(Icon::CLOSE))
            .with_tip("Clear the Filter");
        parts.head("head", "Files", vec![clear.off(self.filter.is_empty())]);
        parts.field(
            "filter",
            Field {
                hint: "Filter",
                tools: vec![Tool::letters("case", "Aa", self.has_case).with_tip("Match Case")],
                ..Field::new(&self.filter)
            },
        );
        let found = format!("{} of {MANY} files", self.files.count());
        let said = if self.done.is_empty() {
            found
        } else {
            format!("{found}. {}", self.done)
        };
        parts.words("found", said, Tone::Neutral);
        let source: Rc<dyn LineSource> = Rc::clone(&self.files) as _;
        parts.list(
            "files",
            Rows::new(source)
                .chosen(self.chosen)
                .empty("No file has such a name"),
        );
    }

    fn heard(&mut self, part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match (part, said) {
            ("filter", Said::Typed(text)) => {
                self.filter = text;
                self.filter();
            }
            ("filter", Said::Pressed(_)) => {
                self.has_case ^= true;
                self.filter();
            }
            ("head", Said::Pressed(_)) => {
                self.filter.clear();
                self.filter();
                self.asks.keyboard("filter");
            }
            ("files", Said::Chose(at)) => self.chosen = at,
            ("files", Said::Took(at, _)) => {
                self.done = format!("Opened {}", name_of(self.files.0[at]))
            }
            ("files", Said::Tool(at, _)) => {
                self.done = format!("Opened {} beside it", name_of(self.files.0[at]))
            }
            _ => {}
        }
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }
}

/// A line of each kind.
struct Kinds {
    is_open: bool,
    is_on: bool,
    speed: String,
    chosen: Option<usize>,
    asks: Asks,
}

/// Where the value stands that can be typed over.
const SPEED: usize = 5;

impl Kinds {
    fn lines(&self) -> Vec<ListLine> {
        let line = |name: &str| ListLine {
            name: name.to_owned(),
            ..ListLine::default()
        };
        let head = |name: &str, count: usize| ListLine {
            is_head: true,
            says: vec![(count.to_string(), Tone::Neutral)],
            ..line(name)
        };
        let said = |text: &str, tone| vec![(text.to_owned(), tone)];
        let code =
            |number, text: &str, marked: std::ops::Range<usize>, becomes: Option<&str>| ListLine {
                number: Some(LineNumber {
                    now: number,
                    most: 480,
                }),
                is_code: true,
                marked,
                becomes: becomes.map(str::to_owned),
                ..line(text)
            };
        let mut lines = vec![
            head("Tests", 3),
            ListLine {
                sign: Some(LineSign::Icon(Icon::CHECK, Ink::Tone(Tone::Success))),
                says: said("12 ms", Tone::Neutral),
                ..line("a gate opens")
            },
            ListLine {
                sign: Some(LineSign::Icon(Icon::CLOSE, Ink::Tone(Tone::Danger))),
                says: said("failed", Tone::Danger),
                opens: Some(self.is_open),
                ..line("a lamp goes out")
            },
        ];
        if self.is_open {
            lines.push(ListLine {
                depth: 1,
                is_quiet: true,
                ..line("is 0.4 and should be 0")
            });
        }
        lines.push(head("Values", 2));
        lines.push(ListLine {
            keeps_room: true,
            value: Some(LineValue::new(self.speed.clone())),
            tools: vec![LineTool::new(Icon::EDIT, "Change It")],
            ..line("speed")
        });
        lines.push(ListLine {
            keeps_room: true,
            value: Some(LineValue {
                before: "0".to_owned(),
                now: "7.27".to_owned(),
                tone: Some(Tone::Warning),
            }),
            ..line("height")
        });
        lines.push(head("Breakpoints", 1));
        lines.push(ListLine {
            point: Some((Tone::Danger, self.is_on)),
            says: said("line 60", Tone::Neutral),
            is_quiet: !self.is_on,
            ..line("Gate.hor")
        });
        lines.push(head("Commits", 1));
        lines.push(ListLine {
            labels: vec![
                ("main".to_owned(), Ink::Kind(Family::Script)),
                ("release-0.1".to_owned(), Ink::Kind(Family::Scene)),
            ],
            note: "yesterday".to_owned(),
            ..line("A gate opens with a sound")
        });
        lines.push(head("Hits", 2));
        lines.push(ListLine {
            is_bold: true,
            sign: Some(LineSign::File(
                files::kind_of(std::path::Path::new("Gate.hor")).0,
            )),
            ..line("Gate.hor")
        });
        lines.push(code(60, "let speed = 7.5;", 4..9, None));
        lines.push(code(
            472,
            "body.move(speed * dt);",
            10..15,
            Some("velocity"),
        ));
        lines
    }

    /// The name of the line that is at a place now.
    fn name(&self, at: usize) -> String {
        self.lines()
            .get(at)
            .map(|line| line.name.clone())
            .unwrap_or_default()
    }
}

impl ViewModel for Kinds {
    type Pick = ();

    fn build(&self, parts: &mut Parts) {
        parts.head("head", "Lines of Every Kind", Vec::new());
        parts.tools(
            "tools",
            vec![
                Tool::choice("closed", "Closed", !self.is_open),
                Tool::choice("open", "Open", self.is_open),
                Tool::new("slow", "Slow Down")
                    .with_variant(Variant::Secondary)
                    .apart(),
            ],
        );
        parts.list(
            "lines",
            Rows::new(Rc::new(self.lines()))
                .chosen(self.chosen)
                .heads_apart(),
        );
    }

    fn heard(&mut self, _part: &'static str, said: Said, _ctx: &mut EventCtx) {
        match said {
            Said::Pressed(id) if id == "slow" => self.speed = "2.5".to_owned(),
            Said::Pressed(id) => self.is_open = id == "open",
            Said::Chose(at) => self.chosen = at,
            Said::Switched(at) if self.name(at) == "a lamp goes out" => self.is_open ^= true,
            Said::Switched(_) => self.is_on ^= true,
            Said::Tool(at, _) => {
                self.asks
                    .write("lines", at, LinePart::Value, self.speed.clone(), "")
            }
            Said::Wrote(_, text) => self.speed = text,
            _ => {}
        }
    }

    fn asks(&mut self) -> &mut Asks {
        &mut self.asks
    }
}

pub struct ToolViews {
    ui: Ui,
    views: [WidgetId; 3],
    axes: WidgetId,
}

/// How somebody is turned who looks from one of the six ends of the axes, by its number.
fn turn_from(end: usize) -> Quat {
    use std::f32::consts::{FRAC_PI_2, PI};
    match end {
        0 => Quat::from_rotation_y(FRAC_PI_2),
        1 => Quat::from_rotation_y(-FRAC_PI_2),
        2 => Quat::from_rotation_x(-FRAC_PI_2),
        3 => Quat::from_rotation_x(FRAC_PI_2),
        4 => Quat::IDENTITY,
        _ => Quat::from_rotation_y(PI),
    }
}

impl ToolViews {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let files = ui.add(View::of(Search::new()));
        let kinds = ui.add(View::of(Kinds {
            is_open: true,
            is_on: true,
            speed: "7.5".to_owned(),
            chosen: Some(SPEED),
            asks: Asks::default(),
        }));
        let changes = ui.add(View::of(Changes::default()));
        let axes = ui.add(ViewAxes::new(
            Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.45),
        ));
        let place = Style {
            anchor: Origin::BottomRight,
            pivot: Some(Origin::BottomRight),
            position: vec2(-24.0, -2.0),
            size: Vec2::splat(view_axes::SIDE),
            ..Style::default()
        };
        ui.set_style(axes, place);
        ui.set_focus(Some(files));
        Self {
            ui,
            views: [files, kinds, changes],
            axes,
        }
    }
}

impl GalleryScene for ToolViews {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let (edge, room) = (24.0, ctx.viewport);
        let wide = ((room.width - edge * 4.0) / 3.0).clamp(200.0, 480.0);
        for (at, id) in self.views.into_iter().enumerate() {
            let place = Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(edge + at as f32 * (wide + edge), 64.0),
                size: vec2(wide, (room.height - 64.0 - 72.0).max(200.0)),
                ..Style::default()
            };
            self.ui.set_style(id, place);
        }
        self.ui.update(ctx.input, room, dt);
        let done: Vec<_> = self.ui.drain_actions().collect();
        for (from, action) in done {
            if from == self.axes
                && let Action::Selected(end) = action
                && let Some(axes) = self.ui.get_mut::<ViewAxes>(from)
            {
                axes.turn = turn_from(end);
            }
        }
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
            (
                "Down / Up",
                "a line, or from the field into the list and back",
            ),
            ("Left / Right", "close and open"),
            ("Space", "switch a point"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
