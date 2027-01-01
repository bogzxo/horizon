//! Plays the game from outside, for an editor and the agents in it: `Drive` of the bridge.
//!
//! Every question is one of ticks. The game stands still until so many are wanted, takes what is pressed in each of them, and
//! stands still again, so whoever asks may think for as long as they like. It works the same in a window and without one. Only
//! frames from another place or of another size need a game without a window, because nobody's view should jump about.

use std::{
    cell::RefCell,
    collections::VecDeque,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use horizon::{
    GameEngine, Unseen, UnseenFrame, UnseenTrial,
    bridge::{
        drive::{Drive, Driven, Film, Look, Measure, Press, Run},
        json::{Value, json},
    },
    gameplay::{GameplayHost, Question, TestEnd},
    glam::{Vec2, Vec3},
    input::{GamepadInput, GamepadSnapshot, InputEvent, Key, MouseButton, Scroll},
    scene::{EntityId, World},
};

use crate::game::{Pushed, heard};

/// So long the game may make no tick before whoever asked hears of it. A level that is read for the first time takes a while.
const STUCK: Duration = Duration::from_secs(60);
/// A line of HIDL may wait for something, but not for longer than this many ticks.
const LONGEST_LINE: u32 = 1200;
/// Ticks for which everything waits until something is there that shall be clicked. A layout comes with the first tick, and a menu
/// a moment after the click that opens it.
const TO_APPEAR: u32 = 30;
/// Characters of all lines that go into one answer.
const MOST_SAID: usize = 12_000;
/// Parts of layouts that are named where one wasn't found.
const MOST_PARTS: usize = 30;
/// Characters of a value that somebody asked for alone.
const LONGEST_VALUE: usize = 4_000;
/// The gamepad that `Pad.A` and the others are on.
const PAD: u64 = 0xD21E;

pub struct Driver {
    host: Option<Rc<RefCell<GameplayHost>>>,
    pushed: Rc<RefCell<Pushed>>,
    waiting: VecDeque<(i64, Drive)>,
    now: Option<Now>,
    drawing: Drawing,
    /// The size of the last frame that was drawn, for places that are given in its pixels.
    drawn: Option<[u32; 2]>,
    /// What is held on the gamepad.
    pad: Vec<GamepadInput>,
    /// Somebody wants it to stand still, whatever it was asked for before.
    halts: bool,
    /// How the scene test went that this game was started for, when it is over.
    test: Option<Value>,
    /// The scene is there with its models. Before that nothing is answered, or things would fall through a floor that comes later.
    is_ready: bool,
}

type Drawing = Arc<Mutex<Frames>>;
type Times = Rc<RefCell<Option<Result<Value, String>>>>;

/// Frames that were asked for.
#[derive(Default)]
struct Frames {
    /// How many aren't there yet.
    left: u32,
    /// What went wrong with one.
    refused: Option<String>,
    /// What is missing in one, by its number.
    missing: Vec<(u32, String)>,
}

enum Now {
    Run(Box<Running>),
    Line { id: i64, ticks: u32, seen: u64, since: Instant, was_running: bool },
    Trial { id: i64, times: Times },
}

struct Running {
    id: i64,
    run: Run,
    questions: Vec<Question>,
    until: Option<Question>,
    /// Ticks that went by, and how many the game had made when that was counted.
    done: u32,
    seen: u64,
    /// The last tick that has its frame and its row.
    shown: Option<u32>,
    rows: Vec<Value>,
    frames: Vec<Value>,
    /// What is held, and the tick it is let go in.
    held: Vec<(u32, Held)>,
    since: Instant,
    /// Ticks for which it has waited for something to click.
    waited: u32,
    /// Why it ended before its time.
    stopped: Option<&'static str>,
    why: Option<String>,
    is_over: bool,
}

#[derive(Clone)]
enum Held {
    Action(String),
    Key(Key),
    Pad(GamepadInput),
    Mouse(MouseButton, Vec2),
    /// The pointer is on its way from one place to another, since a tick.
    Drag(MouseButton, Vec2, Vec2, u32),
}

impl Driver {
    pub fn new(host: Option<Rc<RefCell<GameplayHost>>>, pushed: Rc<RefCell<Pushed>>) -> Self {
        heard().listens = true;
        Self { host, pushed, waiting: VecDeque::new(), now: None, drawing: Drawing::default(), drawn: None, pad: Vec::new(), halts: false, test: None, is_ready: false }
    }

    /// Called at the beginning of every frame, with a new question or without one. What it lets begin runs in the same frame.
    pub fn answer(&mut self, engine: &mut GameEngine, asked: Option<(i64, Drive)>) -> Vec<Driven> {
        if let Some(asked) = asked {
            self.halts |= asked.1 == Drive::Hold;
            self.waiting.push_back(asked);
            // The same frame asks once more, when all messages are read.
            return Vec::new();
        }
        let mut answers = Vec::new();
        if !self.is_ready {
            #[cfg(feature = "nanite")]
            let loads = engine.loads_models();
            #[cfg(not(feature = "nanite"))]
            let loads = false;
            self.is_ready = engine.scenes.world().is_some() && !loads;
            if !self.is_ready {
                if !self.waiting.is_empty() {
                    engine.scenes.commands.request_redraw_after(Duration::from_millis(5));
                }
                return answers;
            }
        }
        loop {
            if self.drawing().left > 0 {
                break;
            }
            match self.now.take() {
                Some(Now::Run(running)) => match self.go_on(engine, running) {
                    Ok(running) => self.now = Some(Now::Run(running)),
                    Err(answer) => {
                        answers.push(answer);
                        continue;
                    }
                },
                Some(Now::Line { id, ticks, seen, since, was_running }) => match self.line_goes_on(engine, id, ticks, seen, since, was_running) {
                    Ok(now) => self.now = Some(now),
                    Err(answer) => {
                        answers.push(answer);
                        continue;
                    }
                },
                Some(Now::Trial { id, times }) => {
                    let done = times.borrow_mut().take();
                    match done {
                        Some(result) => {
                            let result = result.map(|times| self.with_state(engine, json!({ "times": times })));
                            answers.push(Driven { request_id: id, result });
                            continue;
                        }
                        None => self.now = Some(Now::Trial { id, times }),
                    }
                }
                None => {
                    let Some((id, what)) = self.waiting.pop_front() else { break };
                    if let Some(answer) = self.begin(engine, id, what) {
                        answers.push(answer);
                    }
                    continue;
                }
            }
            break;
        }
        if self.now.is_some() || self.drawing().left > 0 {
            engine.scenes.commands.request_frame();
        }
        let hurries = self.now.is_some();
        if let Some(unseen) = engine.resources.get_mut::<Unseen>() {
            unseen.hurries = hurries;
        }
        answers
    }

    fn drawing(&self) -> std::sync::MutexGuard<'_, Frames> {
        self.drawing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&mut self, engine: &mut GameEngine, id: i64, what: Drive) -> Option<Driven> {
        let done = |result| Some(Driven { request_id: id, result });
        match what {
            Drive::Run(run) => match self.begin_run(engine, id, run) {
                Ok(running) => {
                    self.now = Some(Now::Run(Box::new(running)));
                    None
                }
                Err(why) => done(Err(why)),
            },
            Drive::GoOn => {
                if let Some(why) = self.stands_at_fault() {
                    return done(Err(why));
                }
                if let Some(host) = &self.host {
                    host.borrow_mut().resume();
                }
                engine.scenes.paused = false;
                engine.scenes.commands.request_frame();
                done(Ok(self.with_state(engine, json!({}))))
            }
            Drive::Hold => {
                engine.scenes.paused = true;
                self.halts = self.waiting.iter().any(|(_, what)| *what == Drive::Hold);
                done(Ok(self.with_state(engine, json!({}))))
            }
            Drive::Evaluate { code } => {
                if let Some(value) = self.read_only(&code) {
                    return done(Ok(self.with_state(engine, json!({ "value": value }))));
                }
                let was_running = !engine.scenes.paused;
                let began = self.begin_line(engine, &code);
                match began {
                    Ok(()) => {
                        let seen = self.pushed.borrow().ticks;
                        self.now = Some(Now::Line { id, ticks: 0, seen, since: Instant::now(), was_running });
                        None
                    }
                    Err(why) => done(Err(why)),
                }
            }
            Drive::Measure(measure) => match self.measure(engine, measure) {
                Ok(times) => {
                    self.now = Some(Now::Trial { id, times });
                    None
                }
                Err(why) => done(Err(why)),
            },
        }
    }

    fn stands_at_fault(&self) -> Option<String> {
        let host = self.host.as_ref()?.borrow();
        host.fault().map(|fault| format!("the game stopped at a fault and makes no tick until it is repaired: {fault}"))
    }

    fn begin_run(&mut self, engine: &mut GameEngine, id: i64, run: Run) -> Result<Running, String> {
        if let Some(why) = run.refuses() {
            return Err(why);
        }
        let asks = !run.read.is_empty() || run.until.is_some();
        if asks && self.host.is_none() {
            return Err("the project has no scripts, and values are read through them. `scene_read` shows the entities".into());
        }
        let questions = run.read.iter().map(|read| Question::new(read)).collect::<Result<_, _>>()?;
        let until = run.until.as_deref().map(Question::new).transpose()?;
        if run.ticks > 0 {
            if let Some(why) = self.stands_at_fault() {
                return Err(why);
            }
            if self.is_held(engine) {
                return Err("a debugger holds the game in the middle of a tick. Let it go on there first".into());
            }
            if self.test.is_some() {
                return Err("the test is over, and the game was only there for it".into());
            }
            if let Some(host) = &self.host {
                host.borrow_mut().resume();
            }
        }
        let is_new = self.pushed.borrow().ticks == 0;
        for event in &run.events {
            // What is clicked later may only be there by then.
            self.check(engine, event, event.at == 0 && !is_new)?;
        }
        if let Some(film) = &run.film {
            self.camera(engine, film.look.as_ref())?;
            view_of(film)?;
            let is_plain = film.look.is_none() && film.view.is_none();
            if !engine.resources.contains::<Unseen>() && !is_plain {
                return Err("this game is played in a window, so its frames are what the window shows".into());
            }
        }
        // Whoever only looks doesn't stop a game that somebody else plays.
        if run.ticks > 0 {
            engine.scenes.paused = true;
        }
        *self.drawing() = Frames::default();
        let seen = self.pushed.borrow().ticks;
        Ok(Running {
            id,
            run,
            questions,
            until,
            done: 0,
            seen,
            shown: None,
            rows: Vec::new(),
            frames: Vec::new(),
            held: Vec::new(),
            since: Instant::now(),
            waited: 0,
            stopped: None,
            why: None,
            is_over: false,
        })
    }

    /// What is to be done after the last tick and before the next one. An error is the answer, as nothing is left to do.
    fn go_on(&mut self, engine: &mut GameEngine, mut running: Box<Running>) -> Result<Box<Running>, Driven> {
        let answer = |result| Driven { request_id: running.id, result };
        let refused = self.drawing().refused.take();
        if let Some(why) = refused {
            self.let_go(engine, &mut running.held);
            return Err(answer(Err(why)));
        }
        let missing = std::mem::take(&mut self.drawing().missing);
        for (number, missing) in missing {
            if let Some(frame) = running.frames.get_mut(number as usize) {
                frame["missing"] = missing.into();
            }
        }
        let ticks = self.pushed.borrow().ticks;
        let went = ticks.saturating_sub(running.seen) as u32;
        if went > 0 {
            (running.seen, running.since) = (ticks, Instant::now());
            running.done += went;
        }
        if !running.is_over {
            self.look_at_test(engine);
            running.stopped = self.stops(engine, &running);
            running.is_over = running.done >= running.run.ticks || running.stopped.is_some();
        }
        let is_shown = running.shown == Some(running.done);
        if !is_shown && (went > 0 || running.shown.is_none() || running.is_over) {
            running.shown = Some(running.done);
            let is_asked = running.is_over || running.run.looks.contains(&running.done);
            let due = |every: Option<u32>| is_asked || every.is_some_and(|every| running.done.is_multiple_of(every));
            if !running.questions.is_empty() && due(running.run.every) {
                let row = self.row(&running.questions);
                running.rows.push(row);
            }
            // The frame at the end is the one that whoever asked wants to see most.
            if running.run.film.as_ref().is_some_and(|film| due(film.every))
                && let Some(film) = running.run.film.clone()
            {
                match self.draw(engine, &film, running.frames.len() as u32) {
                    Ok(frame) => running.frames.push(frame),
                    Err(why) => {
                        self.let_go(engine, &mut running.held);
                        return Err(Driven { request_id: running.id, result: Err(why) });
                    }
                }
                return Ok(running);
            }
        }
        if running.is_over {
            self.let_go(engine, &mut running.held);
            let mut told = json!({ "ticks": running.done });
            for (name, list) in [("rows", &mut running.rows), ("frames", &mut running.frames)] {
                if !list.is_empty() {
                    told[name] = std::mem::take(list).into();
                }
            }
            if let Some(stopped) = running.stopped {
                told["stopped"] = stopped.into();
            }
            if let Some(why) = running.why {
                told["why"] = why.into();
            }
            return Err(Driven { request_id: running.id, result: Ok(self.with_state(engine, told)) });
        }
        if went > 0 || running.done == 0 && running.held.is_empty() {
            if let Some(why) = self.puts_off(engine, &mut running) {
                // It ends here, with a row and a frame that show how it stands.
                (running.why, running.stopped, running.is_over, running.shown) = (Some(why), Some("nothing_to_click"), true, None);
                return self.go_on(engine, running);
            }
            self.press(engine, &mut running);
        }
        engine.scenes.step();
        Ok(running)
    }

    /// Puts everything off by a tick that is still to come while something isn't there yet that shall be clicked now. Says why
    /// if that has taken too long.
    fn puts_off(&self, engine: &mut GameEngine, running: &mut Running) -> Option<String> {
        let now = running.done;
        let names = running.run.events.iter().filter(|event| event.at == now).filter_map(|event| event.click_on.as_deref());
        let Some(why) = names.filter_map(|name| self.place_of(engine, name).err()).next() else {
            running.waited = 0;
            return None;
        };
        if running.waited == TO_APPEAR {
            return Some(why);
        }
        running.waited += 1;
        running.run.ticks += 1;
        let later = running.run.events.iter_mut().map(|event| &mut event.at).chain(running.run.looks.iter_mut().filter(|look| **look > now));
        later.filter(|at| **at >= now).for_each(|at| *at += 1);
        None
    }

    /// Why the game doesn't go on although not all ticks have gone by.
    fn stops(&self, engine: &GameEngine, running: &Running) -> Option<&'static str> {
        if engine.exiting() {
            return Some("ended");
        }
        if self.halts {
            return Some("held");
        }
        if self.test.is_some() {
            return Some("test");
        }
        if let Some(host) = &self.host {
            let host = host.borrow();
            if host.fault().is_some() {
                return Some("fault");
            }
            if host.is_stopped() {
                return Some("breakpoint");
            }
            if let Some(until) = &running.until
                && host.ask(until).is_ok_and(|seen| seen.holds == Some(true))
            {
                return Some("until");
            }
        }
        (running.since.elapsed() > STUCK).then_some("stuck")
    }

    /// Whether a script stands still in a tick that isn't over, or is about to go on in it.
    fn is_held(&self, engine: &GameEngine) -> bool {
        engine.scenes.is_held() || self.host.as_ref().is_some_and(|host| host.borrow().is_stopped())
    }

    /// Notes how the scene test went, if this game was started for one.
    fn look_at_test(&mut self, engine: &GameEngine) {
        if self.test.is_none()
            && let (Some(host), Some(world)) = (&self.host, engine.scenes.world())
            && let Some(end) = host.borrow_mut().test_end(world)
        {
            let (result, why, at) = match end {
                TestEnd::Passed => ("passed", None, None),
                TestEnd::Failed { why, at } => ("failed", Some(why), at),
                TestEnd::Stopped { at } => ("stopped", None, at),
            };
            let at = at.map(|(file, line)| json!({ "file": file, "line": line }));
            self.test = Some(json!({ "result": result, "reason": why, "at": at }));
        }
    }

    fn row(&self, questions: &[Question]) -> Value {
        let Some(host) = &self.host else { return Value::Null };
        let host = host.borrow();
        let values = questions.iter().map(|question| match host.ask(question) {
            Ok(seen) => seen.text.into(),
            Err(why) => json!({ "error": why }),
        });
        json!({ "tick": host.tick(), "values": values.collect::<Vec<Value>>() })
    }

    /// The state that every answer has.
    fn with_state(&self, engine: &GameEngine, mut told: Value) -> Value {
        let tick = self.host.as_ref().map_or_else(|| self.pushed.borrow().ticks, |host| host.borrow().tick());
        told["tick"] = tick.into();
        told["ticksPerSecond"] = engine.config.physics_hz.into();
        told["running"] = (!engine.scenes.paused).into();
        told["held"] = self.is_held(engine).into();
        if let Some(test) = &self.test {
            told["test"] = test.clone();
        }
        if let Some(fault) = self.host.as_ref().and_then(|host| host.borrow().fault().cloned()) {
            told["fault"] = json!({ "tick": fault.tick, "path": fault.path, "line": fault.line, "message": fault.message, "hook": fault.hook, "typeName": fault.type_name });
        }
        let (said, before) = {
            let mut heard = heard();
            (std::mem::take(&mut heard.lines), std::mem::take(&mut heard.left_out))
        };
        if !said.is_empty() {
            // The newest are what matters if there are too many.
            let mut room = MOST_SAID;
            let kept = said.iter().rev().take_while(|(_, _, line)| {
                let fits = room > line.len();
                room = room.saturating_sub(line.len() + 1);
                fits
            });
            let mut lines: Vec<Value> = kept.map(|(tick, wrong, line)| json!({ "tick": tick, "text": line, "wrong": wrong })).collect();
            lines.reverse();
            let left_out = before + said.len() - lines.len();
            if left_out > 0 {
                told["linesLeftOut"] = left_out.into();
            }
            told["log"] = lines.into();
        }
        told
    }

    // ---- inputs -----------------------------------------------------------------------------

    /// What is wrong with an input, before anything is pressed. With `is_there` what it clicks has to be there already.
    fn check(&self, engine: &mut GameEngine, event: &Press, is_there: bool) -> Result<(), String> {
        if let Some(key) = &event.key
            && Button::of(key).is_none()
        {
            return Err(format!("there is no key `{key}`. Keys are called as in project.hor, such as Space, A, Mouse.Left or Pad.A"));
        }
        if let Some(button) = &event.button {
            mouse_button(Some(button))?;
        }
        if let Some(action) = &event.action
            && let Some(host) = &self.host
            && !host.borrow().knows_action(action)
        {
            return Err(format!("the project has no action `{action}`. They stand under `actions` in project.hor"));
        }
        if let Some(name) = &event.click_on
            && is_there
        {
            self.place_of(engine, name)?;
        }
        Ok(())
    }

    /// Lets go what is held for long enough, and presses what comes with the next tick.
    fn press(&mut self, engine: &mut GameEngine, running: &mut Running) {
        let now = running.done;
        let (over, mut held): (Vec<_>, Vec<_>) = std::mem::take(&mut running.held).into_iter().partition(|(until, _)| *until <= now);
        let mut over = over;
        self.let_go(engine, &mut over);
        for (until, held) in &held {
            if let Held::Drag(_, from, to, since) = held {
                let share = (now - since) as f32 / (until - since).max(1) as f32;
                engine.input.push(InputEvent::moved(from.lerp(*to, share)));
            }
        }
        let events: Vec<Press> = running.run.events.iter().filter(|event| event.at == now).cloned().collect();
        for event in events {
            let until = now + event.lasts.unwrap_or(1).max(1);
            if let Some(action) = event.action {
                let mut pushed = self.pushed.borrow_mut();
                pushed.actions.retain(|(name, ..)| *name != action);
                pushed.actions.push((action.clone(), event.value.unwrap_or(1.0), true));
                held.retain(|(_, held)| !matches!(held, Held::Action(name) if *name == action));
                held.push((until, Held::Action(action)));
            } else if let Some(button) = event.key.as_deref().and_then(Button::of) {
                match button {
                    Button::Key(key) => {
                        engine.input.push(InputEvent::key(key, true));
                        held.push((until, Held::Key(key)));
                    }
                    Button::Mouse(button) => {
                        let at = engine.input.mouse;
                        engine.input.push(InputEvent::mouse(button, true, at));
                        held.push((until, Held::Mouse(button, at)));
                    }
                    Button::Pad(button) => {
                        if self.pad.is_empty() {
                            engine.input.push(InputEvent::GamepadConnected { id: PAD, name: "Agent".into() });
                        }
                        self.pad.push(button);
                        self.show_pad(engine);
                        held.push((until, Held::Pad(button)));
                    }
                }
            } else if let Some(text) = event.text {
                engine.input.push(InputEvent::Text(text));
            } else if let Some(way) = event.look {
                engine.input.push(InputEvent::MouseMotion(way.into()));
            } else if let Some(lines) = event.scroll {
                engine.input.push(InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, lines))));
            } else {
                let button = mouse_button(event.button.as_ref()).unwrap_or(MouseButton::Left);
                let named = event.click_on.as_deref().and_then(|name| self.place_of(engine, name).ok());
                let from = event.click.map(|at| self.point(engine, at)).or(named);
                let to = event.move_to.map(|at| self.point(engine, at));
                let Some(at) = from.or(to) else { continue };
                engine.input.push(InputEvent::moved(at));
                if let Some(from) = from {
                    engine.input.push(InputEvent::mouse(button, true, from));
                    held.push((until, to.map_or(Held::Mouse(button, from), |to| Held::Drag(button, from, to, now))));
                }
            }
        }
        running.held = held;
    }

    fn let_go(&mut self, engine: &mut GameEngine, held: &mut Vec<(u32, Held)>) {
        for (_, held) in held.drain(..) {
            match held {
                Held::Action(name) => self.pushed.borrow_mut().actions.retain(|(action, ..)| *action != name),
                Held::Key(key) => engine.input.push(InputEvent::key(key, false)),
                Held::Mouse(button, at) => engine.input.push(InputEvent::mouse(button, false, at)),
                Held::Drag(button, _, to, _) => {
                    engine.input.push(InputEvent::moved(to));
                    engine.input.push(InputEvent::mouse(button, false, to));
                }
                Held::Pad(button) => {
                    self.pad.retain(|other| *other != button);
                    self.show_pad(engine);
                    if self.pad.is_empty() {
                        engine.input.push(InputEvent::GamepadDisconnected(PAD));
                    }
                }
            }
        }
    }

    fn show_pad(&self, engine: &mut GameEngine) {
        engine.input.push(InputEvent::GamepadState { id: PAD, state: GamepadSnapshot::holding(&self.pad) });
    }

    /// A pixel of the last frame as a place in the view of the game.
    fn point(&self, engine: &GameEngine, at: [f32; 2]) -> Vec2 {
        let view = engine.viewport();
        let of = self.drawn.map_or(view.size(), |[width, height]| Vec2::new(width as f32, height as f32));
        Vec2::from(at) / of * view.size()
    }

    /// Where an entity or a part of a layout is in the view.
    fn place_of(&self, engine: &mut GameEngine, name: &str) -> Result<Vec2, String> {
        if let Some(place) = engine.part_of_a_layout(name) {
            return Ok(place.center());
        }
        let view = engine.viewport();
        let world = engine.scenes.world().ok_or("no scene runs")?;
        let entity = self.entity(world, name).ok_or_else(|| {
            let parts = match engine.parts_to_click() {
                None => "no layout is shown now".to_owned(),
                Some(parts) if parts.is_empty() => "the layout that is shown has nothing to click".to_owned(),
                Some(parts) => format!("the layouts have no such part. What can be clicked there: {}", parts.iter().take(MOST_PARTS).cloned().collect::<Vec<_>>().join(", ")),
            };
            format!("there is no entity `{name}`, and {parts}")
        })?;
        horizon::scene2d::screen_place(world, entity, view).ok_or_else(|| format!("`{name}` isn't in view, so nobody could click on it"))
    }

    fn entity(&self, world: &World, name: &str) -> Option<EntityId> {
        if let Some(host) = &self.host {
            let host = host.borrow();
            if let Some((id, _)) = world.iter().find(|(id, _)| host.scene_path(*id) == Some(name)) {
                return Some(id);
            }
        }
        let last = name.rsplit('/').next().unwrap_or(name);
        world.iter().find(|(_, entity)| entity.name == last).map(|(id, _)| id)
    }

    // ---- frames -----------------------------------------------------------------------------

    fn camera(&self, engine: &GameEngine, look: Option<&Look>) -> Result<Outside, String> {
        let Some(look) = look else { return Ok(Outside::default()) };
        let world = engine.scenes.world().ok_or("no scene runs")?;
        let entity = look.entity.as_deref().map(|name| self.entity(world, name).ok_or_else(|| format!("there is no entity `{name}`"))).transpose()?;
        #[cfg(feature = "nanite")]
        if self.host.as_ref().is_some_and(|host| host.borrow().is_3d()) || world.query::<horizon::components3d::Camera3D>().next().is_some() {
            use horizon::{components3d::{Camera3D, SeenView3D}, render3d::{Camera, Projection3D}};
            let own = |id| SeenView3D::of(world, id, 1.0).map(|view| view.as_drawn());
            if let Some(camera) = entity.and_then(own) {
                return Ok(Outside { camera: Some(camera), ..Outside::default() });
            }
            let active = world.iter().find(|(id, _)| world.get::<Camera3D>(*id).is_some_and(|camera| camera.active) && world.hierarchy_enabled(*id));
            let mut camera = active.and_then(|(id, _)| own(id)).unwrap_or_else(Camera::default);
            if let Some(fov) = look.fov {
                camera.projection = Projection3D::Perspective { fov: fov.clamp(1.0, 170.0) };
            }
            if let Some(height) = look.height {
                camera.projection = Projection3D::Orthographic { height: height.max(0.01) };
            }
            let subject = entity.and_then(|id| world.world_matrix(id)).map(|matrix| matrix.to_scale_rotation_translation());
            if let Some((size, _, place)) = subject {
                let far = size.abs().max_element().clamp(0.5, 200.0) * 3.0;
                camera.position = place + Vec3::new(1.0, 0.8, 1.0).normalize() * far;
                camera.rotation = looks_at(camera.position, place);
            }
            if let Some(from) = &look.from {
                let [x, y, z] = from[..] else { return Err("the place of a camera in 3D has three numbers".into()) };
                camera.position = Vec3::new(x, y, z);
                if let Some((_, _, place)) = subject {
                    camera.rotation = looks_at(camera.position, place);
                }
            }
            if let Some(at) = look.at {
                camera.rotation = looks_at(camera.position, at.into());
            }
            return Ok(Outside { camera: Some(camera), ..Outside::default() });
        }
        let place = entity.and_then(|id| world.world_position(id));
        let from = match look.from.as_deref() {
            Some([x, y, ..]) => Some(Vec2::new(*x, *y)),
            Some(_) => return Err("the middle of a frame in 2D has two numbers".into()),
            None => place,
        };
        let shown = horizon::camera::ActiveCamera2D::shown(world).map(|active| active.camera);
        let from = from.or_else(|| shown.as_ref().map(|camera| camera.position)).unwrap_or_default();
        let zoom = look.zoom.or_else(|| shown.as_ref().map(|camera| camera.zoom)).unwrap_or(1.0);
        Ok(Outside { flat: Some((from, zoom.clamp(0.001, 1000.0))), ..Outside::default() })
    }

    fn draw(&mut self, engine: &mut GameEngine, film: &Film, number: u32) -> Result<Value, String> {
        let outside = self.camera(engine, film.look.as_ref())?;
        let file = PathBuf::from(&film.folder).join(format!("frame_{number:05}.png"));
        let drawing = self.drawing.clone();
        self.drawing().left += 1;
        let is_done = move |result: Result<Option<String>, String>| {
            let mut drawing = drawing.lock().unwrap_or_else(PoisonError::into_inner);
            drawing.left -= 1;
            match result {
                Ok(None) => {}
                Ok(Some(missing)) => drawing.missing.push((number, missing)),
                Err(why) => _ = drawing.refused.get_or_insert(why),
            }
        };
        let tick = self.host.as_ref().map_or_else(|| self.pushed.borrow().ticks, |host| host.borrow().tick());
        let told = json!({ "file": file, "tick": tick });
        if engine.resources.contains::<Unseen>() {
            #[cfg_attr(not(feature = "nanite"), expect(unused_variables))]
            let view = view_of(film)?;
            let frame = UnseenFrame {
                file,
                size: film.size,
                as_window: film.as_window,
                flat: outside.flat,
                #[cfg(feature = "nanite")]
                look: outside.camera,
                #[cfg(feature = "nanite")]
                view,
                quick: film.quick,
                follows: number > 0 && film.every == Some(1),
            };
            self.drawn = Some(film.size);
            if let Some(unseen) = engine.resources.get_mut::<Unseen>() {
                unseen.draw(frame, is_done);
            }
        } else {
            let view = engine.viewport().size() * engine.scale_factor();
            self.drawn = Some([view.x as u32, view.y as u32]);
            engine.scenes.commands.capture_pixels(move |frame| {
                is_done(frame.and_then(|frame| frame.save_png(&file)).map(|()| None).map_err(|why| why.to_string()));
            });
        }
        Ok(told)
    }

    fn measure(&mut self, engine: &mut GameEngine, measure: Measure) -> Result<Times, String> {
        #[cfg_attr(not(feature = "nanite"), expect(unused_variables))]
        let outside = self.camera(engine, measure.look.as_ref())?;
        let Some(unseen) = engine.resources.get_mut::<Unseen>() else {
            return Err("this game is played in a window. Measure one that has none, so that nothing else is in its times".into());
        };
        let trial = UnseenTrial {
            frames: measure.frames,
            size: measure.size,
            #[cfg(feature = "nanite")]
            look: outside.camera,
        };
        let times = Times::default();
        let told = times.clone();
        let size = measure.size;
        unseen.measure(trial, move |result| {
            *told.borrow_mut() = Some(result.map(|times| {
                let three = |[middle, slow, slowest]: [f32; 3]| json!({ "median": middle, "p99": slow, "max": slowest });
                let counts: horizon::bridge::json::Map<String, Value> = times.counts.iter().map(|(name, count)| ((*name).to_owned(), (*count).into())).collect();
                json!({
                    "size": size,
                    "gpuMs": times.gpu.map(three),
                    "cpuMs": three(times.cpu),
                    "steps": times.steps.iter().map(|(name, ms)| json!([name, ms])).collect::<Vec<_>>(),
                    "parts": times.parts,
                    "counts": counts,
                    "drawCalls": times.draw_calls,
                })
            }));
        });
        Ok(times)
    }

    // ---- a line of HIDL ---------------------------------------------------------------------

    /// The value of `code` when it only reads something. That needs no tick, so a game that went back in time keeps what
    /// came after it, and one that stopped at a fault can still be asked.
    fn read_only(&self, code: &str) -> Option<String> {
        let question = Question::new(code.trim()).ok()?.at_length(LONGEST_VALUE);
        self.host.as_ref()?.borrow().ask(&question).ok().map(|answered| answered.text)
    }

    fn begin_line(&mut self, engine: &mut GameEngine, code: &str) -> Result<(), String> {
        if let Some(why) = self.stands_at_fault() {
            return Err(why);
        }
        if self.is_held(engine) {
            return Err("a debugger holds the game in the middle of a tick, and has its own way to read and set values there".into());
        }
        let host = self.host.clone().ok_or("the project has no scripts, so there is nothing that could run a line of HIDL")?;
        let mut host = host.borrow_mut();
        host.resume();
        engine.scenes.paused = true;
        let world = engine.scenes.world_mut().ok_or("no scene runs")?;
        host.run_outside(world, code).map_err(|why| why.to_string())
    }

    fn line_goes_on(&mut self, engine: &mut GameEngine, id: i64, ticks: u32, seen: u64, since: Instant, was_running: bool) -> Result<Now, Driven> {
        let now = self.pushed.borrow().ticks;
        let host = self.host.clone();
        let answer = |result| Driven { request_id: id, result };
        let Some(host) = host else { return Err(answer(Err("the scripts are gone".into()))) };
        let ended = match engine.scenes.world_mut() {
            Some(world) => host.borrow_mut().outside_end(world),
            None => Some(Err("the scene is gone".into())),
        };
        if let Some(result) = ended {
            engine.scenes.paused = !was_running;
            let result = result.map(|value| {
                let told = value.map_or_else(|| json!({}), |value| json!({ "value": value }));
                self.with_state(engine, told)
            });
            return Err(answer(result));
        }
        let (ticks, since) = if now > seen { (ticks + (now - seen) as u32, Instant::now()) } else { (ticks, since) };
        if ticks >= LONGEST_LINE || since.elapsed() > STUCK || self.halts {
            if let Some(world) = engine.scenes.world_mut() {
                host.borrow_mut().stop_outside(world);
            }
            engine.scenes.paused = !was_running;
            return Err(answer(Err(format!("it still waited for something after {ticks} ticks, so it was ended"))));
        }
        engine.scenes.step();
        Ok(Now::Line { id, ticks, seen: now, since, was_running })
    }
}

/// Where somebody looks from who doesn't look through the camera of the game.
#[derive(Default)]
struct Outside {
    #[cfg(feature = "nanite")]
    camera: Option<horizon::render3d::Camera>,
    /// In 2D the middle of the frame and how much larger everything is.
    flat: Option<(Vec2, f32)>,
}

#[cfg(feature = "nanite")]
fn looks_at(from: Vec3, to: Vec3) -> horizon::glam::Quat {
    use horizon::glam::{Mat3, Quat};
    let back = (from - to).normalize_or(Vec3::Z);
    // Straight up or down there is no right side, so any will do.
    let right = Vec3::Y.cross(back).normalize_or(Vec3::X);
    Quat::from_mat3(&Mat3::from_cols(right, back.cross(right), back))
}

#[cfg(feature = "nanite")]
fn view_of(film: &Film) -> Result<Option<horizon::render3d::DebugView>, String> {
    use horizon::render3d::DebugView;
    let named = |name: &String| {
        let all = || DebugView::ALL.map(DebugView::name).join(", ");
        DebugView::from_name(name).ok_or_else(|| format!("there is no view `{name}`, only {}", all()))
    };
    film.view.as_ref().map(named).transpose()
}

#[cfg(not(feature = "nanite"))]
fn view_of(film: &Film) -> Result<(), String> {
    film.view.as_ref().map_or(Ok(()), |_| Err("this player has no 3D renderer, so there are no views of it".into()))
}

fn mouse_button(name: Option<&String>) -> Result<MouseButton, String> {
    Ok(match name.map(|name| name.to_ascii_lowercase()).as_deref() {
        None | Some("left") => MouseButton::Left,
        Some("right") => MouseButton::Right,
        Some("middle") => MouseButton::Middle,
        Some(other) => return Err(format!("there is no mouse button `{other}`, only left, right and middle")),
    })
}

enum Button {
    Key(Key),
    Mouse(MouseButton),
    Pad(GamepadInput),
}

impl Button {
    fn of(name: &str) -> Option<Self> {
        match name.split_once('.') {
            None => Key::parse(name).map(Self::Key),
            Some(("Mouse", name)) => mouse_button(Some(&name.to_owned())).ok().map(Self::Mouse),
            Some(("Pad", name)) => GamepadInput::parse(name).map(Self::Pad),
            Some(_) => None,
        }
    }
}
