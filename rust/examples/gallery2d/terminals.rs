//! Terminals in tabs, as a tool has them, with what shells would have written into them, so that every state is there at once:
//! commands that passed, failed and run, a pane beside another, and a task that has ended. No program is started.

use std::cell::Cell;
use std::rc::Rc;

use horizon::prelude::*;
use horizon::terminal::split_tree::SplitOrientation;
use horizon::ui::prelude::*;
use horizon::ui::terminal_tabs::{TerminalEvent, TerminalTabId, TerminalTabs};

use super::{Control, GalleryScene};

const PROMPT: &str = "\u{1b}]133;A\u{7}\u{1b}[34myard \u{1b}[35mmain \u{1b}[32m\u{203a}\u{1b}[0m \u{1b}]133;B\u{7}";
const NOW: f64 = 1_000.0;

/// What a shell writes from the line that was typed on. Without a code the command still runs.
struct Command {
    tab: usize,
    pane: usize,
    began: f64,
    at: &'static str,
    line: &'static str,
    writes: &'static str,
    ends: Option<(f64, i32)>,
}

const COMMANDS: &[Command] = &[
    Command {
        tab: 0,
        pane: 0,
        began: 60.0,
        at: "10:31",
        line: "git status --short",
        writes: "\u{1b}[33m M\u{1b}[0m scripts/Gate.hor\r\n\u{1b}[33m M\u{1b}[0m scripts/PlayerController.hor\r\n\
                 \u{1b}[32m??\u{1b}[0m tools/pick/Cargo.toml\r\n",
        ends: Some((60.04, 0)),
    },
    Command {
        tab: 0,
        pane: 0,
        began: 120.0,
        at: "10:32",
        line: "hidl test",
        writes: "\u{1b}[32mok\u{1b}[0m  the_player_takes_the_first_coin      2.1 s\r\n\
                 \u{1b}[32mok\u{1b}[0m  the_last_coin_opens_the_gate         6.4 s\r\n",
        ends: Some((132.8, 0)),
    },
    Command {
        tab: 0,
        pane: 0,
        began: 180.0,
        at: "10:33",
        line: "cargo build -p pick",
        writes: "\u{1b}[32m   Compiling\u{1b}[0m pick v0.1.0\r\n\u{1b}[31merror[E0308]\u{1b}[0m: mismatched types\r\n\
                 \u{1b}[34m  -->\u{1b}[0m tools/pick/src/ground.rs:54:25\r\n\
                 \u{1b}[31merror\u{1b}[0m: could not compile `pick` (bin \"pick\") due to 1 previous error\r\n",
        ends: Some((181.9, 101)),
    },
    Command {
        tab: 0,
        pane: 1,
        began: 150.0,
        at: "10:19",
        line: "hidl run --watch",
        writes: "10:19:04  \u{1b}[32mrun\u{1b}[0m   scene Main, 41 entities\r\n\
                 10:26:51  \u{1b}[35mswap\u{1b}[0m  PlayerController.hor, 3 lines\r\n",
        ends: None,
    },
    Command {
        tab: 1,
        pane: 0,
        began: 150.0,
        at: "10:19",
        line: "hidl serve",
        writes: "listening\r\n",
        ends: None,
    },
    Command {
        tab: 2,
        pane: 0,
        began: 180.0,
        at: "10:33",
        line: "cargo test -p pick",
        writes: "\u{1b}[31merror\u{1b}[0m: test failed\r\n",
        ends: Some((184.0, 101)),
    },
];

pub struct Terminals {
    ui: Ui,
    id: WidgetId,
    clock: Rc<Cell<f64>>,
    of_day: Rc<Cell<&'static str>>,
    tabs: Vec<TerminalTabId>,
    /// How many halves of the commands are written. A pane sees the time once a frame, so a frame writes one.
    written: usize,
    is_light: bool,
    said: String,
}

impl Terminals {
    pub fn new() -> Self {
        let clock = Rc::new(Cell::new(0.0));
        let of_day = Rc::new(Cell::new(""));
        let mut terminals = TerminalTabs::new();
        let (seconds, says) = (Rc::clone(&clock), Rc::clone(&of_day));
        terminals.set_time(move || seconds.get(), move || says.get().to_owned());
        terminals.set_offers_agent(true);
        let tabs: Vec<_> = ["yard", "server", "pick"]
            .map(|name| {
                let tab = terminals.open_tab(None, None, false);
                terminals.rename_tab(tab, Some(name.to_owned()));
                tab
            })
            .into();
        terminals.select_tab(tabs[0]);
        terminals.split_active(SplitOrientation::Horizontal);
        let mut ui = Ui::new();
        let id = ui.add(terminals);
        ui.set_focus(Some(id));
        Self {
            ui,
            id,
            clock,
            of_day,
            tabs,
            written: 0,
            is_light: false,
            said: String::new(),
        }
    }

    /// Writes the next half of a command. When all is written the clock goes on from there.
    fn write_more(&mut self, dt: f32) {
        let Some(command) = COMMANDS.get(self.written / 2) else {
            self.clock.set(self.clock.get().max(NOW) + f64::from(dt));
            return;
        };
        let is_first = self.written.is_multiple_of(2);
        self.written += 1;
        self.of_day.set(command.at);
        let is_the_last = |at: usize| {
            let later = COMMANDS.get(at + 1..).unwrap_or_default();
            !later.iter().any(|next| (next.tab, next.pane) == (command.tab, command.pane))
        };
        let text = match (is_first, command.ends) {
            (true, _) => {
                self.clock.set(command.began);
                format!("{PROMPT}{}\r\n\u{1b}]133;C\u{7}{}", command.line, command.writes)
            }
            (false, Some((ended, code))) => {
                self.clock.set(ended);
                let next = if is_the_last(self.written / 2 - 1) { PROMPT } else { "" };
                format!("\u{1b}]133;D;{code}\u{7}{next}")
            }
            (false, None) => return,
        };
        let tab = self.tabs[command.tab];
        let Some(terminals) = self.ui.get_mut::<TerminalTabs>(self.id) else {
            return;
        };
        if let Some(tab) = terminals.tab_mut(tab) {
            let pane = tab.pane_ids()[command.pane];
            if let Some(pane) = tab.splits.pane_mut(pane) {
                pane.feed_str(&text);
            }
        }
    }

    /// What a tool would do about what the terminals say, as far as it can be done without a shell.
    fn hear(&mut self) {
        let Some(terminals) = self.ui.get_mut::<TerminalTabs>(self.id) else {
            return;
        };
        for event in terminals.take_events() {
            match event {
                TerminalEvent::NewRequested => {
                    terminals.open_tab(None, None, false);
                }
                TerminalEvent::SplitRequested => {
                    terminals.split_active(SplitOrientation::Horizontal);
                }
                TerminalEvent::SessionDirty => {}
                other => self.said = format!("{other:?}"),
            }
        }
    }
}

impl GalleryScene for Terminals {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        if ctx.input.pressed(Key::F4) {
            self.is_light = !self.is_light;
            self.ui.set_theme(if self.is_light { Theme::solstice_light() } else { Theme::solstice_dark() });
        }
        self.write_more(dt);
        self.ui.set_style(
            self.id,
            Style {
                size: (ctx.viewport.size() - vec2(40.0, 140.0)).max(vec2(100.0, 60.0)),
                position: vec2(20.0, 115.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );
        self.ui.update(ctx.input, ctx.viewport, dt);
        self.hear();
    }

    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        f.draw_ui(&mut self.ui);
        super::workbench::caption(f, &self.said);
    }

    fn controls(&self) -> Vec<Control> {
        vec![Control {
            input: "F4",
            action: "dark or light",
        }]
    }
}
