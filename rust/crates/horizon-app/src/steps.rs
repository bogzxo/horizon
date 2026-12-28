//! Uses a window by a list of steps, for tests and for whoever has no hands, such as an agent.
//!
//! `HORIZON_STEPS` names a file with one step on a line. Each begins when the window has nothing more to do for the one before.
//!
//! ```text
//! press add              press the part with this name, or the first one that shows this text
//! type Milk and honey    type a text into what has the keyboard
//! key ctrl+a             press a key, or several at once
//! wait 300               milliseconds
//! scale 150              show the window as a display at 150 % does
//! shot out/list.png      save what the window shows
//! parts                  print what is in the window: the name of each part, what it is, what it shows and where it is
//! say done               print a word
//! close                  close the window
//! ```
//!
//! A step that can't be done ends the program with the exit code 1.
use crate::window::App;
use horizon::input::{InputEvent, Key, Modifiers, MouseButton, parse_chord};
use horizon::{GameEngine, Opened, WindowSize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Frames that a window gets to do what a step has begun. What it shows then says whether there is more.
const FRAMES: u32 = 3;
/// A window may move something all the time, so nobody waits for longer than this until it rests.
const MOST: Duration = Duration::from_millis(600);

pub struct Steps {
    left: VecDeque<String>,
    /// What is pressed in the next frames, one after the other.
    hands: VecDeque<InputEvent>,
    since: Instant,
    /// The frame of the window in which the last step or press was done.
    frame: u32,
    until: Option<Instant>,
}

impl Steps {
    pub fn from_environment() -> Option<Self> {
        let path = std::env::var_os("HORIZON_STEPS")?;
        let read = std::fs::read_to_string(&path);
        let text = read.unwrap_or_else(|why| {
            eprintln!("HORIZON_STEPS: {} can't be read: {why}", path.to_string_lossy());
            std::process::exit(1);
        });
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
        Some(Self { left: lines.map(str::to_owned).collect(), hands: VecDeque::new(), since: Instant::now(), frame: 0, until: None })
    }

    /// Goes on by a frame. Gives how long the window may rest until the next one.
    pub fn go_on(&mut self, window: &mut Opened<App>) -> Duration {
        const FRAME: Duration = Duration::from_millis(8);
        window.redraw();
        let engine = window.engine();
        let app = engine.top_scene_mut::<App>();
        let (frame, is_busy) = app.map_or((self.frame, true), |app| (app.frames(), app.is_busy()));
        if let Some(event) = self.hands.pop_front() {
            engine.push_input(event);
            (self.frame, self.since) = (frame, Instant::now());
            return FRAME;
        }
        let rests = frame.wrapping_sub(self.frame) >= FRAMES && (!is_busy || self.since.elapsed() > MOST);
        if !rests || self.until.is_some_and(|until| Instant::now() < until) {
            return FRAME;
        }
        self.until = None;
        let Some(line) = self.left.pop_front() else { return Duration::MAX };
        (self.frame, self.since) = (frame, Instant::now());
        if let Err(why) = self.step(engine, &line) {
            eprintln!("HORIZON_STEPS: `{line}` failed: {why}");
            std::process::exit(1);
        }
        FRAME
    }

    fn step(&mut self, engine: &mut GameEngine, line: &str) -> Result<(), String> {
        let (word, rest) = line.split_once(' ').map_or((line, ""), |(word, rest)| (word, rest.trim()));
        match word {
            "press" => {
                let place = engine.part_of_a_layout(rest).ok_or_else(|| format!("no part with the name or text `{rest}`"))?;
                let at = place.center();
                self.hands.extend([
                    InputEvent::moved(at),
                    InputEvent::mouse(MouseButton::Left, true, at),
                    InputEvent::mouse(MouseButton::Left, false, at),
                ]);
            }
            "type" => self.hands.push_back(InputEvent::Text(rest.to_owned())),
            "key" => {
                let keys = parse_chord(rest).or_else(|| Key::parse(rest).map(|key| vec![key]));
                let keys = keys.ok_or_else(|| format!("unknown key `{rest}`"))?;
                let held = keys.iter().fold(Modifiers::default(), |held, key| with(held, *key));
                self.hands.push_back(InputEvent::Modifiers(held));
                self.hands.extend(keys.iter().map(|key| InputEvent::key(*key, true)));
                self.hands.extend(keys.iter().rev().map(|key| InputEvent::key(*key, false)));
                self.hands.push_back(InputEvent::Modifiers(Modifiers::default()));
            }
            "wait" => {
                let milliseconds = rest.parse().map_err(|_| "`wait` takes milliseconds, as in `wait 300`")?;
                self.until = Some(Instant::now() + Duration::from_millis(milliseconds));
            }
            "scale" => {
                let percent: f32 = rest.parse().map_err(|_| "`scale` takes percent, as in `scale 150`")?;
                if !(50.0..=400.0).contains(&percent) {
                    return Err("`scale` must be between 50 and 400".into());
                }
                let commands = &mut engine.scenes.commands;
                let grows = percent / 100.0 / commands.interface_scale();
                commands.set_interface_scale(percent / 100.0);
                let size = engine.viewport().size() * engine.scale_factor() * grows;
                let size = [size.x.round() as u32, size.y.round() as u32];
                engine.scenes.commands.request_inner_size(WindowSize::Physical(size));
            }
            "shot" => engine.scenes.commands.capture_screenshot(rest),
            "parts" => print!("{}", engine.top_scene_mut::<App>().map(|app| app.parts()).unwrap_or_default()),
            "say" => println!("{rest}"),
            "close" => engine.top_scene_mut::<App>().ok_or("no window is open")?.close(),
            _ => return Err("unknown step".into()),
        }
        Ok(())
    }
}

fn with(held: Modifiers, key: Key) -> Modifiers {
    match key {
        Key::ControlLeft | Key::ControlRight => Modifiers { control: true, ..held },
        Key::ShiftLeft | Key::ShiftRight => Modifiers { shift: true, ..held },
        Key::AltLeft | Key::AltRight => Modifiers { alt: true, ..held },
        Key::SuperLeft | Key::SuperRight => Modifiers { super_key: true, ..held },
        _ => held,
    }
}
