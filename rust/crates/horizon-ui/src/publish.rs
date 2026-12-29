//! The window that makes a package of a project: for which place, into which folder, what is in it and how large, and what would go
//! wrong for those who get it. While it works, the same window says how far it is.
//!
//! The form builds nothing and reads no file. The program gives it the places, the contents and what it found, and does what the
//! form asks for ([`PublishEvent`]).
mod access;
mod draw;
#[cfg(test)]
mod tests;

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, Pointer, ScrollUnit};

use crate::accessibility::AccessNode;
use crate::controls::TextBox;
use crate::look::Family;
use crate::motion::Glide;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

const LONGEST_PATH: usize = 400;
/// How far one turn of the wheel goes.
const WHEEL: f32 = 60.0;
/// More lines of what the tools say aren't kept.
const MOST_LINES: usize = 600;

/// Somewhere a package can go, such as a system or a browser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishPlace {
    pub id: String,
    pub name: String,
    /// What comes out of it, in a few words.
    pub says: String,
    /// Its size, or why it can't be made here, at the end of the row.
    pub end: String,
    /// It can't be made on this computer. It can be chosen, so that somebody reads why.
    pub refuses: bool,
    /// The words of the button, such as `Publish for Windows`.
    pub button: String,
}

/// Something to decide besides the place, such as how scripts are packed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishChoice {
    pub id: String,
    pub name: String,
    pub names: Vec<String>,
    pub chosen: usize,
    /// What the chosen one means.
    pub says: String,
}

/// One kind of files in the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackagePart {
    pub name: String,
    pub bytes: u64,
    /// The size with its unit.
    pub says: String,
    pub family: Family,
}

/// What is in the package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Package {
    /// The files are being looked through.
    #[default]
    Reads,
    Is {
        /// All of it in a few words, such as `96 MB, 41 files, 12 left out`.
        says: String,
        parts: Vec<PackagePart>,
    },
}

/// Something that was looked at before anybody publishes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishCheck {
    pub id: String,
    /// `Success`, `Warning` or `Danger`, or `Neutral` as long as it is being looked at.
    pub tone: Tone,
    pub says: String,
    /// What can be done about it. Empty if there is nothing to do.
    pub button: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StepState {
    #[default]
    Waits,
    Runs,
    Done,
    /// There was nothing to do.
    Skipped,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishStep {
    pub name: String,
    pub state: StepState,
    /// How long it took.
    pub end: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishButton {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PublishRun {
    #[default]
    Ready,
    Runs,
    Done {
        title: String,
        /// Where it is.
        says: String,
        buttons: Vec<PublishButton>,
    },
    Failed {
        title: String,
        says: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishEvent {
    Close,
    /// Another place was chosen. The contents and the checks follow.
    Place(String),
    /// The folder is another one.
    Folder(String),
    Browse,
    Choice(String, usize),
    /// The button of a check, or of what was made.
    Press(String),
    Publish,
    /// What runs shall stop.
    Stop,
}

/// What can be pressed or has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Close,
    Place(usize),
    Folder,
    Browse,
    Choice(usize),
    /// One of the names of a choice.
    ChoiceName(usize, usize),
    Check(usize),
    Result(usize),
    Cancel,
    Publish,
}

pub struct PublishForm {
    project: String,
    /// What there is to know about it, beside its name.
    about: String,
    places: Vec<PublishPlace>,
    chosen: usize,
    folder: TextBox,
    choices: Vec<PublishChoice>,
    package: Package,
    checks: Vec<PublishCheck>,
    steps: Vec<PublishStep>,
    lines: Vec<String>,
    run: PublishRun,
    /// At the left of the foot, such as how long it took the last time.
    hint: String,
    has_keyboard: Part,
    scroll: f32,
    glide: Glide,
    beat: f32,
    pointer: Option<Vec2>,
    armed: Option<Part>,
    bounds: Rect,
    events: Vec<PublishEvent>,
}

impl Default for PublishForm {
    fn default() -> Self {
        Self::new()
    }
}

impl PublishForm {
    /// How high a window is in which all of a usual one can be seen.
    pub const HEIGHT: f32 = 560.0;

    #[must_use]
    pub fn new() -> Self {
        let mut folder = TextBox::new("");
        folder.set_max_length(LONGEST_PATH);
        Self {
            project: String::new(),
            about: String::new(),
            places: Vec::new(),
            chosen: 0,
            folder,
            choices: Vec::new(),
            package: Package::Reads,
            checks: Vec::new(),
            steps: Vec::new(),
            lines: Vec::new(),
            run: PublishRun::Ready,
            hint: String::new(),
            has_keyboard: Part::Place(0),
            scroll: 0.0,
            glide: Glide::default(),
            beat: 0.0,
            pointer: None,
            armed: None,
            bounds: Rect::ZERO,
            events: Vec::new(),
        }
    }

    /// The name of what is published, and what there is to know about it, such as its version.
    pub fn set_project(&mut self, project: impl Into<String>, about: impl Into<String>) {
        (self.project, self.about) = (project.into(), about.into());
    }

    fn title(&self) -> String {
        format!("Publish {}", self.project)
    }

    /// Where a package can go. The place that was chosen stays chosen if it is still there.
    pub fn set_places(&mut self, places: Vec<PublishPlace>) {
        let was = self.chosen_place().map(|place| place.id.clone());
        self.places = places;
        self.chosen = was.and_then(|id| self.places.iter().position(|place| place.id == id)).unwrap_or(0);
        if matches!(self.has_keyboard, Part::Place(_)) {
            self.has_keyboard = Part::Place(self.chosen);
        }
    }

    /// Chooses the place with this id, without an event.
    pub fn choose_place(&mut self, id: &str) -> bool {
        let Some(at) = self.places.iter().position(|place| place.id == id) else { return false };
        self.chosen = at;
        if matches!(self.has_keyboard, Part::Place(_)) {
            self.has_keyboard = Part::Place(at);
        }
        true
    }

    #[must_use]
    pub fn chosen_place(&self) -> Option<&PublishPlace> {
        self.places.get(self.chosen)
    }

    pub fn set_folder(&mut self, folder: &str) {
        if self.folder.text() != folder {
            self.folder.set_text(folder);
        }
    }

    #[must_use]
    pub fn folder(&self) -> &str {
        self.folder.text()
    }

    pub fn set_choices(&mut self, choices: Vec<PublishChoice>) {
        self.choices = choices;
    }

    pub fn set_package(&mut self, package: Package) {
        self.package = package;
    }

    #[must_use]
    pub const fn package(&self) -> &Package {
        &self.package
    }

    pub fn set_checks(&mut self, checks: Vec<PublishCheck>) {
        self.checks = checks;
    }

    #[must_use]
    pub fn checks(&self) -> &[PublishCheck] {
        &self.checks
    }

    pub fn set_steps(&mut self, steps: Vec<PublishStep>) {
        self.steps = steps;
    }

    /// Adds a line of what the tools say.
    pub fn say(&mut self, line: impl Into<String>) {
        if self.lines.len() == MOST_LINES {
            self.lines.remove(0);
        }
        self.lines.push(line.into());
    }

    #[must_use]
    pub fn said(&self) -> &[String] {
        &self.lines
    }

    pub fn set_hint(&mut self, hint: impl Into<String>) {
        self.hint = hint.into();
    }

    /// What it does now. The next run begins without the lines of the last one.
    pub fn set_run(&mut self, run: PublishRun) {
        if run == self.run {
            return;
        }
        let was_running = self.is_running();
        self.run = run;
        self.scroll = 0.0;
        if self.is_running() {
            self.lines.clear();
            self.has_keyboard = Part::Cancel;
        } else if was_running {
            let has_buttons = matches!(&self.run, PublishRun::Done { buttons, .. } if !buttons.is_empty());
            self.has_keyboard = if has_buttons { Part::Result(0) } else { Part::Publish };
        } else {
            self.has_keyboard = Part::Place(self.chosen);
        }
    }

    #[must_use]
    pub const fn run(&self) -> &PublishRun {
        &self.run
    }

    #[must_use]
    pub const fn is_running(&self) -> bool {
        matches!(self.run, PublishRun::Runs)
    }

    /// Whether the button can be pressed.
    #[must_use]
    pub fn can_publish(&self) -> bool {
        let has_place = self.chosen_place().is_some_and(|place| !place.refuses);
        has_place && !self.is_running() && !self.folder.text().trim().is_empty()
    }

    pub fn take_events(&mut self) -> Vec<PublishEvent> {
        std::mem::take(&mut self.events)
    }

    /// The middle of the row or button with this id, as long as it can be seen. None before the first frame that has the form.
    #[must_use]
    pub fn place_of(&self, id: &str) -> Option<Vec2> {
        if self.bounds.is_empty() {
            return None;
        }
        let is_it = |part: &Part| match part {
            Part::Place(at) => self.places[*at].id == id,
            Part::Check(at) => self.checks[*at].id == id,
            Part::Result(at) => self.results().get(*at).is_some_and(|button| button.id == id),
            _ => false,
        };
        let places = self.places(self.bounds);
        places.parts.iter().find(|(part, _)| is_it(part)).map(|(_, area)| area.center())
    }

    fn results(&self) -> &[PublishButton] {
        match &self.run {
            PublishRun::Done { buttons, .. } => buttons,
            _ => &[],
        }
    }

    fn choose(&mut self, at: usize) {
        if at >= self.places.len() || at == self.chosen || self.is_running() {
            return;
        }
        self.chosen = at;
        if matches!(self.has_keyboard, Part::Place(_)) {
            self.has_keyboard = Part::Place(at);
        }
        // What was made was for another place.
        self.run = PublishRun::Ready;
        self.scroll = 0.0;
        self.events.push(PublishEvent::Place(self.places[at].id.clone()));
    }

    fn set_choice(&mut self, at: usize, name: usize) {
        if let Some(choice) = self.choices.get_mut(at)
            && name < choice.names.len()
            && choice.chosen != name
        {
            choice.chosen = name;
            self.events.push(PublishEvent::Choice(choice.id.clone(), name));
        }
    }

    fn publish(&mut self) {
        if self.can_publish() {
            self.events.push(PublishEvent::Publish);
        }
    }

    fn press(&mut self, part: Part) {
        match part {
            Part::Close => self.events.push(PublishEvent::Close),
            Part::Place(at) => {
                self.has_keyboard = part;
                self.choose(at);
            }
            Part::Browse => self.events.push(PublishEvent::Browse),
            Part::Choice(at) => {
                let next = self.choices.get(at).map(|choice| (choice.chosen + 1) % choice.names.len().max(1));
                self.set_choice(at, next.unwrap_or(0));
            }
            Part::ChoiceName(at, name) => {
                self.has_keyboard = Part::Choice(at);
                self.set_choice(at, name);
            }
            Part::Check(at) => {
                if let Some(check) = self.checks.get(at) {
                    self.events.push(PublishEvent::Press(check.id.clone()));
                }
            }
            Part::Result(at) => {
                if let Some(button) = self.results().get(at) {
                    let id = button.id.clone();
                    self.events.push(PublishEvent::Press(id));
                }
            }
            Part::Cancel if self.is_running() => self.events.push(PublishEvent::Stop),
            Part::Cancel => self.events.push(PublishEvent::Close),
            Part::Publish => self.publish(),
            Part::Folder => {}
        }
    }

    /// What Tab goes through, in this order.
    fn stops(&self) -> Vec<Part> {
        if self.is_running() {
            return vec![Part::Cancel];
        }
        let mut stops = vec![Part::Place(self.chosen), Part::Folder, Part::Browse];
        stops.extend((0..self.choices.len()).map(Part::Choice));
        if self.run == PublishRun::Ready {
            stops.extend((0..self.checks.len()).filter(|at| !self.checks[*at].button.is_empty()).map(Part::Check));
        }
        stops.extend((0..self.results().len()).map(Part::Result));
        stops.push(Part::Cancel);
        if self.can_publish() {
            stops.push(Part::Publish);
        }
        stops.push(Part::Close);
        stops
    }

    fn tab(&mut self, by: isize) {
        let stops = self.stops();
        let now = stops.iter().position(|part| *part == self.has_keyboard).unwrap_or(0) as isize;
        self.has_keyboard = stops[(now + by).rem_euclid(stops.len() as isize) as usize];
        if self.has_keyboard == Part::Folder {
            self.folder.select_all();
        }
        self.reveal();
    }

    /// A check that has the keyboard comes into sight.
    fn reveal(&mut self) {
        let places = self.places(self.bounds);
        if let (Part::Check(_), Some(area)) = (self.has_keyboard, places.area_of(self.has_keyboard)) {
            let above = (places.list.y - area.y).max(0.0);
            let below = (area.bottom() - places.list.bottom()).max(0.0);
            self.scroll = (self.scroll + below - above).clamp(0.0, places.most());
        }
    }

    fn ask_folder(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(area) = self.places(ctx.bounds).area_of(Part::Folder) else { return false };
        let mut child = ctx.nested(area);
        self.folder.event(&mut child, event);
        let is_other = child.take_actions().contains(&Action::Changed);
        let took_it = child.consumed();
        ctx.absorb(child);
        if is_other {
            self.events.push(PublishEvent::Folder(self.folder.text().to_owned()));
        }
        took_it
    }

    fn key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) -> bool {
        let held = event.modifiers;
        let part = self.has_keyboard;
        match key {
            Key::Tab if !held.control && !held.alt => self.tab(if held.shift { -1 } else { 1 }),
            // What runs ends only with its button.
            Key::Escape if self.is_running() => {}
            Key::Escape => self.events.push(PublishEvent::Close),
            Key::Enter | Key::KeypadEnter => match part {
                Part::Place(_) | Part::Folder | Part::Choice(_) => self.publish(),
                _ => self.press(part),
            },
            _ if part == Part::Folder => return self.ask_folder(ctx, event),
            _ if held.control || held.alt => return false,
            Key::Space => self.press(part),
            Key::Up | Key::Down if matches!(part, Part::Place(_)) => {
                let next = self.chosen.checked_add_signed(if key == Key::Up { -1 } else { 1 });
                if let Some(next) = next {
                    self.choose(next);
                }
            }
            Key::Left | Key::Right => {
                let Part::Choice(at) = part else { return false };
                let now = self.choices.get(at).map_or(0, |choice| choice.chosen);
                if let Some(next) = now.checked_add_signed(if key == Key::Left { -1 } else { 1 }) {
                    self.set_choice(at, next);
                }
            }
            _ => return false,
        }
        true
    }

    fn part_at(&self, at: Vec2) -> Option<Part> {
        self.places(self.bounds).part_at(at).filter(|part| self.is_free(*part))
    }

    fn is_free(&self, part: Part) -> bool {
        match part {
            Part::Cancel | Part::Close => true,
            Part::Publish => self.can_publish(),
            _ => !self.is_running(),
        }
    }

    fn on_pointer(&mut self, ctx: &mut EventCtx, event: &Event, pointer: &Pointer) -> bool {
        let before = self.pointer.replace(pointer.position);
        let places = self.places(self.bounds);
        let part_at = |at: Vec2| places.part_at(at).filter(|part| self.is_free(*part));
        let (was, part) = (before.and_then(part_at), part_at(pointer.position));
        match pointer.phase {
            Phase::Move => {
                if self.armed == Some(Part::Folder) || self.armed.is_none() && part == Some(Part::Folder) {
                    self.ask_folder(ctx, event);
                }
                if part != was {
                    ctx.redraw();
                }
                false
            }
            Phase::Down if pointer.button == MouseButton::Left => {
                let Some(part) = part else { return false };
                ctx.focus();
                self.armed = Some(part);
                if part == Part::Folder {
                    self.has_keyboard = part;
                    self.ask_folder(ctx, event);
                }
                true
            }
            Phase::Down => false,
            Phase::Up | Phase::Cancel => {
                let Some(armed) = self.armed.take() else { return false };
                if armed == Part::Folder {
                    self.ask_folder(ctx, event);
                } else if pointer.phase == Phase::Up && part == Some(armed) {
                    self.press(armed);
                }
                true
            }
        }
    }
}

impl Widget for PublishForm {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(self.node(bounds))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.folder.theme_changed(theme);
    }

    fn measure(&self, _font: &horizon_graphics::Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.draw(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.bounds = ctx.bounds;
        let before = self.events.len();
        let took_it = match &event.event {
            InputEvent::Pointer(pointer) => self.on_pointer(ctx, event, pointer),
            InputEvent::Scroll(scroll) => {
                let places = self.places(ctx.bounds);
                let most = places.most();
                if scroll.unit == ScrollUnit::Lines {
                    let moves = self.glide.wheel(self.scroll, -scroll.delta.y * WHEEL, most);
                    if moves {
                        ctx.request_smooth();
                    }
                    moves
                } else {
                    let was = self.scroll;
                    self.scroll = (was - scroll.pixels(places.list.size()).y).clamp(0.0, most);
                    self.scroll != was
                }
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused => self.key(ctx, event, *key),
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } if ctx.focused && self.accepts_text() => {
                self.ask_folder(ctx, event)
            }
            _ => false,
        };
        if took_it {
            ctx.consume();
            ctx.redraw();
        }
        if self.events.len() > before {
            ctx.emit(Action::Changed);
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.bounds = ctx.bounds;
        if !ctx.hovered && self.pointer.take().is_some_and(|at| self.part_at(at).is_some()) {
            ctx.redraw();
        }
        let places = self.places(ctx.bounds);
        if let Some(area) = places.area_of(Part::Folder) {
            let is_reached = self.has_keyboard == Part::Folder && !self.is_running();
            let folder = &mut self.folder;
            ctx.forward_to(area, is_reached, |child| folder.tick(child, dt));
        }
        let (was, most) = (self.scroll, places.most());
        self.scroll = self.scroll.clamp(0.0, most);
        if self.glide.step(&mut self.scroll, most, dt) {
            ctx.request_smooth();
        }
        if self.scroll != was {
            ctx.redraw();
        }
        if self.is_running() || self.package == Package::Reads {
            self.beat = (self.beat + dt * 0.6).fract();
            ctx.redraw();
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn wants_tab(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        !self.is_running() && self.has_keyboard == Part::Folder
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, point: Vec2) -> Option<Cursor> {
        Some(if self.part_at(point)? == Part::Folder { Cursor::Text } else { Cursor::Pointer })
    }

    fn tooltip_at(&self, _bounds: Rect, point: Vec2) -> Option<String> {
        (self.part_at(point)? == Part::Close).then(|| "Close".to_owned())
    }
}
