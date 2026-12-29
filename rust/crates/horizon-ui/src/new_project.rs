//! The window for a new project of any language: first the language, then what to make of it, its name and its folder.
//!
//! The form knows no language and touches no disk. The program gives it what there is ([`ProjectLanguage`]), says how it is with
//! the folder ([`ProjectForm::set_place`]) and makes the project when the form asks for it ([`ProjectFormEvent::Create`]).
mod access;
mod draw;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Image;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, Pointer, ScrollUnit};

use crate::accessibility::AccessNode;
use crate::controls::TextBox;
use crate::fuzzy::fuzzy_score;
use crate::look::text;
use crate::motion::Glide;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
use draw::Places;

const LONGEST_NAME: usize = 80;
const LONGEST_PATH: usize = 400;
/// How far one turn of the wheel goes.
const WHEEL: f32 = 60.0;
/// The hit of a word that begins with what is typed, over all that only has its letters somewhere.
const BEGINS: i64 = 1 << 40;

/// A language, or a folder without one.
#[derive(Clone, Debug)]
pub struct ProjectLanguage {
    pub id: String,
    pub name: String,
    /// A few letters, such as `rs`, in the color that files of it have.
    pub letters: String,
    pub ink: Option<horizon_core::Color>,
    /// What people know it for.
    pub about: String,
    /// What else it is found by.
    pub words: Vec<String>,
    /// How it is with its tool, such as the version, at the end of the row.
    pub state: String,
    pub tone: Tone,
    /// What to say if its tool isn't there.
    pub missing: Option<MissingTool>,
    pub types: Vec<ProjectType>,
}

/// A tool that isn't there. The project can be made without it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingTool {
    pub title: String,
    pub says: String,
    /// The button that gets it.
    pub button: String,
}

#[derive(Clone, Debug)]
pub enum Thumbnail {
    Image(Image),
    Letters(String),
}

/// One line about what somebody gets, such as how it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFact {
    pub name: String,
    /// The keys that do it, before the words.
    pub keys: String,
    pub says: String,
}

/// What is loaded from the network when the project is made. It is shown before anybody presses the button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDownload {
    /// Where it comes from.
    pub from: String,
    pub says: String,
    pub commands: String,
    /// What else one should know, such as that packages run scripts.
    pub warns: String,
}

/// Something to make in a language.
#[derive(Clone, Debug, Default)]
pub struct ProjectType {
    pub id: String,
    pub name: String,
    pub about: String,
    pub says: String,
    pub words: Vec<String>,
    /// The heading it stands under. Those with the same one stand together.
    pub group: String,
    pub thumbnail: Option<Thumbnail>,
    pub facts: Vec<ProjectFact>,
    pub download: Option<ProjectDownload>,
    /// What comes later, in a sentence.
    pub later: String,
    /// The ids of the options that it has.
    pub options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionValue {
    Switch(bool),
    Text(String),
    /// The names and which one it is.
    Choice(Vec<String>, usize),
    /// Something that is so and can't be changed here.
    Says(String),
}

/// Something that is usually left as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectOption {
    pub id: String,
    pub name: String,
    pub value: OptionValue,
    /// How it is said while the options are folded, such as `Git on`.
    pub short: String,
    /// Somebody set it, so it no longer follows anything.
    pub is_own: bool,
}

/// Which field the program has something to say about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SaysOf {
    #[default]
    Folder,
    Name,
    Word,
}

/// How it is with the folder, or with the name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaceSays {
    pub says: String,
    pub of: SaysOf,
    pub tone: Tone,
    /// Nothing can be made there.
    pub refuses: bool,
    /// Another folder that is free.
    pub instead: Option<String>,
}

/// What is being made now.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectProgress {
    pub title: String,
    pub says: String,
    /// How much is done, from 0 to 1, if anybody knows.
    pub share: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewProject {
    pub language: String,
    pub project_type: String,
    pub name: String,
    /// What the folder, the files and the code call it.
    pub word: String,
    pub folder: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectFormEvent {
    Close,
    /// Another folder shall be picked for the project to stand in.
    Browse,
    /// The language, the type, the name or the folder is another one. [`ProjectForm::set_place`] and the options follow.
    Changed,
    /// The tool of this language shall be got.
    GetTool(String),
    CopyCommands(String),
    Create(NewProject),
    /// What is being made shall stop.
    Stop,
    ShowOutput,
}

/// What can be pressed or has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Close,
    Back,
    Search,
    /// A row of the first page.
    Row(usize),
    Type(usize),
    Name,
    Word,
    Folder,
    Browse,
    Instead,
    GetTool,
    More,
    Option(usize),
    /// One of the names of an option.
    OptionName(usize, usize),
    Copy,
    Output,
    Cancel,
    Create,
}

/// A row of the first page: a language, or one of its types that was searched for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Found {
    language: usize,
    of_type: Option<usize>,
}

pub struct ProjectForm {
    languages: Vec<ProjectLanguage>,
    /// How many of them, from the first, were used last.
    used: usize,
    /// The language that was chosen. The first page is on show without one.
    language: Option<usize>,
    chosen: usize,
    search: TextBox,
    name: TextBox,
    /// The name in a word that folders and code can have. It is on show as soon as it isn't the name itself.
    word: TextBox,
    word_is_own: bool,
    /// Makes that word.
    word_of: fn(&str) -> String,
    folder: TextBox,
    /// The folder that the one of the project goes into while nobody writes another.
    parent: String,
    folder_is_own: bool,
    found: Vec<Found>,
    /// The row that is lit.
    at: Option<usize>,
    has_keyboard: Part,
    options: BTreeMap<String, ProjectOption>,
    /// The lines in which the options that are texts are written.
    lines: BTreeMap<String, TextBox>,
    more: bool,
    place: PlaceSays,
    files: Vec<String>,
    has_output: bool,
    progress: Option<ProjectProgress>,
    failed: Option<(String, String)>,
    scroll: f32,
    glide: Glide,
    /// The chosen type comes into sight with the next tick.
    reveal: bool,
    beat: f32,
    pointer: Option<Vec2>,
    armed: Option<Part>,
    bounds: Rect,
    events: Vec<ProjectFormEvent>,
}

impl ProjectForm {
    /// `used` says how many of the languages, from the first, were used last.
    #[must_use]
    pub fn new(languages: Vec<ProjectLanguage>, used: usize) -> Self {
        let mut name = TextBox::new("");
        name.set_max_length(LONGEST_NAME);
        let mut word = TextBox::new("").bare();
        word.set_max_length(LONGEST_NAME);
        word.set_text_scale(text::SMALL / text::NAME);
        let mut folder = TextBox::new("");
        folder.set_max_length(LONGEST_PATH);
        let mut form = Self {
            languages,
            used,
            language: None,
            chosen: 0,
            search: TextBox::search("Search languages, project types and stacks"),
            name,
            word,
            word_is_own: false,
            word_of: str::to_owned,
            folder,
            parent: String::new(),
            folder_is_own: false,
            found: Vec::new(),
            at: None,
            has_keyboard: Part::Search,
            options: BTreeMap::new(),
            lines: BTreeMap::new(),
            more: false,
            place: PlaceSays::default(),
            files: Vec::new(),
            has_output: false,
            progress: None,
            failed: None,
            scroll: 0.0,
            glide: Glide::default(),
            reveal: false,
            beat: 0.0,
            pointer: None,
            armed: None,
            bounds: Rect::ZERO,
            events: Vec::new(),
        };
        form.look();
        form
    }

    /// A project may have any name, and `word_of` makes the word from it that its folder and its code can have. Without it that is
    /// the name.
    #[must_use]
    pub fn with_words(mut self, word_of: fn(&str) -> String) -> Self {
        self.word_of = word_of;
        self.follow_name();
        self
    }

    /// Other languages or another order, such as once the versions of the tools are known. What was chosen and typed stays.
    pub fn set_languages(&mut self, languages: Vec<ProjectLanguage>, used: usize) {
        let language = self.chosen_language().map(|one| one.id.clone());
        let chosen = self.chosen_type().map(|one| one.id.clone());
        let lit = self.at.and_then(|at| self.found.get(at)).map(|found| self.id_of(*found));
        (self.languages, self.used) = (languages, used);
        self.language = language.and_then(|id| self.languages.iter().position(|one| one.id == id));
        let types = self.chosen_language().map_or(&[][..], |one| &one.types);
        self.chosen = types.iter().position(|one| Some(&one.id) == chosen.as_ref()).unwrap_or(0);
        self.look();
        self.at = lit.and_then(|id| self.found.iter().position(|found| self.id_of(*found) == id));
    }

    fn id_of(&self, found: Found) -> (String, Option<String>) {
        let language = &self.languages[found.language];
        (language.id.clone(), found.of_type.map(|at| language.types[at].id.clone()))
    }

    /// From the first page once more, for the next project. Name and folder are those given.
    pub fn begin(&mut self, name: &str, parent: &str) {
        self.search.set_text("");
        self.language = None;
        self.chosen = 0;
        self.look();
        self.at = None;
        self.has_keyboard = Part::Search;
        self.parent = parent.to_owned();
        (self.folder_is_own, self.word_is_own) = (false, false);
        self.name.set_text(name);
        self.options.values_mut().for_each(|option| option.is_own = false);
        (self.progress, self.failed, self.more) = (None, None, false);
        self.follow_name();
    }

    /// Goes to the types of a language, and to one of them if there is one with this id.
    pub fn open_at(&mut self, language: &str, of_type: Option<&str>) -> bool {
        let Some(at) = self.languages.iter().position(|one| one.id == language) else { return false };
        let of_type = of_type.and_then(|id| self.languages[at].types.iter().position(|one| one.id == id));
        self.go_to(Found { language: at, of_type });
        true
    }

    pub fn take_events(&mut self) -> Vec<ProjectFormEvent> {
        std::mem::take(&mut self.events)
    }

    #[must_use]
    pub fn chosen_language(&self) -> Option<&ProjectLanguage> {
        self.languages.get(self.language?)
    }

    #[must_use]
    pub fn chosen_type(&self) -> Option<&ProjectType> {
        self.chosen_language()?.types.get(self.chosen)
    }

    #[must_use]
    pub fn name(&self) -> &str {
        self.name.text()
    }

    /// What the folder, the files and the code call it.
    #[must_use]
    pub fn word(&self) -> &str {
        self.word.text().trim()
    }

    fn shows_word(&self) -> bool {
        self.has_keyboard == Part::Word || self.word() != self.name().trim()
    }

    #[must_use]
    pub fn folder(&self) -> &str {
        self.folder.text()
    }

    /// The project goes into this folder, in one of its own that is called like it.
    pub fn set_parent(&mut self, parent: &str) {
        self.parent = parent.to_owned();
        self.folder_is_own = false;
        self.follow_name();
        self.changed();
    }

    pub fn set_place(&mut self, place: PlaceSays) {
        self.place = place;
    }

    #[must_use]
    pub const fn place(&self) -> &PlaceSays {
        &self.place
    }

    /// An option for the types that name it. One that somebody [set](Self::own_value) keeps its value.
    pub fn set_option(&mut self, mut option: ProjectOption) {
        if let Some(own) = self.own_value(&option.id).filter(|_| !matches!(option.value, OptionValue::Says(_))) {
            option = ProjectOption { value: own.clone(), is_own: true, ..option };
        }
        if let OptionValue::Text(text) = &option.value {
            let line = self.lines.entry(option.id.clone()).or_insert_with(|| TextBox::new(""));
            if line.text() != text {
                line.set_text(text);
            }
        }
        self.options.insert(option.id.clone(), option);
    }

    #[must_use]
    pub fn option(&self, id: &str) -> Option<&OptionValue> {
        Some(&self.options.get(id)?.value)
    }

    /// The value of an option that somebody has set.
    #[must_use]
    pub fn own_value(&self, id: &str) -> Option<&OptionValue> {
        self.options.get(id).filter(|option| option.is_own).map(|option| &option.value)
    }

    /// The files that the chosen type makes, as they are called with this name.
    pub fn set_files(&mut self, files: Vec<String>) {
        self.files = files;
    }

    /// Whether there is any output to be shown of what is made.
    pub fn set_has_output(&mut self, has_output: bool) {
        self.has_output = has_output;
    }

    /// Another name than the one it began with. The folder goes along.
    pub fn set_name(&mut self, name: &str) {
        self.name.set_text(name);
        self.name.select_all();
        self.follow_name();
        self.changed();
    }

    /// What is being made now, or nothing any more. Until then nothing else can be changed.
    pub fn set_progress(&mut self, progress: Option<ProjectProgress>) {
        if progress.is_some() {
            self.failed = None;
            if self.progress.is_none() {
                self.has_keyboard = Part::Cancel;
            }
        } else if self.progress.is_some() {
            self.has_keyboard = Part::Name;
        }
        self.progress = progress;
    }

    /// It couldn't be made. Name and folder stay for the next try.
    pub fn fail(&mut self, title: impl Into<String>, says: impl Into<String>) {
        self.set_progress(None);
        self.failed = Some((title.into(), says.into()));
    }

    #[must_use]
    pub fn failure(&self) -> Option<(&str, &str)> {
        self.failed.as_ref().map(|(title, says)| (title.as_str(), says.as_str()))
    }

    fn changed(&mut self) {
        self.failed = None;
        self.events.push(ProjectFormEvent::Changed);
    }

    /// The word goes along with the name, and the folder with the word, until somebody writes another one.
    fn follow_name(&mut self) {
        if !self.word_is_own {
            self.word.set_text((self.word_of)(self.name.text().trim()));
        }
        if !self.folder_is_own {
            let folder = std::path::Path::new(&self.parent).join(self.word());
            self.folder.set_text(folder.to_string_lossy());
        }
    }

    /// What is on the first page. The best comes first once something is searched for.
    fn look(&mut self) {
        let typed = self.search.text().trim().to_lowercase();
        if typed.is_empty() {
            self.found = (0..self.languages.len()).map(|language| Found { language, of_type: None }).collect();
            self.at = None;
            return;
        }
        let of = |name: &str, words: &[String]| {
            let begins = |text: &str| text.to_lowercase().split([' ', '-', '.']).any(|word| word.starts_with(&typed)) || text.to_lowercase().starts_with(&typed);
            if begins(name) {
                // The shorter one is meant sooner, so that `c` is C and not C++.
                return Some(2 * BEGINS - name.chars().count() as i64);
            }
            if words.iter().any(|word| begins(word)) {
                return Some(BEGINS);
            }
            fuzzy_score(name, &typed)
        };
        let mut found = Vec::new();
        for (at, language) in self.languages.iter().enumerate() {
            if let Some(score) = of(&language.name, &language.words) {
                found.push((score + 1, Found { language: at, of_type: None }));
            }
            for (of_type, one) in language.types.iter().enumerate() {
                if let Some(score) = of(&one.name, &one.words) {
                    found.push((score, Found { language: at, of_type: Some(of_type) }));
                }
            }
        }
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        // Letters that are only somewhere in a name don't count beside a word that begins with them.
        let is_sure = found.first().is_some_and(|(score, _)| *score >= BEGINS - LONGEST_NAME as i64);
        found.retain(|(score, _)| !is_sure || *score >= BEGINS - LONGEST_NAME as i64);
        self.found = found.into_iter().map(|(_, found)| found).collect();
        self.at = (!self.found.is_empty()).then_some(0);
    }

    fn is_searching(&self) -> bool {
        !self.search.text().trim().is_empty()
    }

    fn go_to(&mut self, found: Found) {
        self.language = Some(found.language);
        self.chosen = found.of_type.unwrap_or(0);
        self.has_keyboard = Part::Name;
        self.name.select_all();
        (self.scroll, self.reveal) = (0.0, true);
        self.changed();
    }

    fn back(&mut self) {
        let was = self.language.take();
        self.has_keyboard = Part::Search;
        self.search.set_text("");
        self.look();
        self.at = self.found.iter().position(|found| Some(found.language) == was);
        (self.scroll, self.reveal) = (0.0, true);
        self.failed = None;
    }

    fn choose(&mut self, at: usize) {
        if at != self.chosen {
            self.chosen = at;
            self.changed();
        }
        self.reveal = true;
    }

    /// The options of the chosen type.
    fn options_now(&self) -> Vec<&ProjectOption> {
        let ids = self.chosen_type().map_or(&[][..], |one| &one.options);
        ids.iter().filter_map(|id| self.options.get(id)).collect()
    }

    fn can_create(&self) -> bool {
        self.chosen_type().is_some() && self.progress.is_none() && !self.place.refuses && !self.name.text().trim().is_empty()
    }

    fn create(&mut self) {
        if !self.can_create() {
            return;
        }
        let (Some(language), Some(one)) = (self.chosen_language(), self.chosen_type()) else { return };
        let wanted = NewProject {
            language: language.id.clone(),
            project_type: one.id.clone(),
            name: self.name.text().trim().to_owned(),
            word: self.word().to_owned(),
            folder: self.folder.text().trim().to_owned(),
        };
        self.failed = None;
        self.events.push(ProjectFormEvent::Create(wanted));
    }

    fn set_value(&mut self, at: usize, value: OptionValue) {
        let Some(id) = self.options_now().get(at).map(|option| option.id.clone()) else { return };
        if let Some(option) = self.options.get_mut(&id) {
            option.value = value;
            option.is_own = true;
        }
        self.changed();
    }

    fn press(&mut self, part: Part) {
        match part {
            Part::Close => self.events.push(ProjectFormEvent::Close),
            Part::Back => self.back(),
            Part::Row(at) => {
                if let Some(found) = self.found.get(at).copied() {
                    self.go_to(found);
                }
            }
            Part::Type(at) => self.choose(at),
            Part::Browse => self.events.push(ProjectFormEvent::Browse),
            Part::Instead => {
                if let Some(folder) = self.place.instead.take() {
                    self.folder.set_text(folder);
                    self.folder_is_own = true;
                    self.has_keyboard = Part::Name;
                    self.changed();
                }
            }
            Part::GetTool => {
                if let Some(id) = self.chosen_language().map(|one| one.id.clone()) {
                    self.events.push(ProjectFormEvent::GetTool(id));
                }
            }
            Part::More => self.more = !self.more,
            Part::Option(at) => {
                let value = self.options_now().get(at).map(|option| option.value.clone());
                match value {
                    Some(OptionValue::Switch(on)) => self.set_value(at, OptionValue::Switch(!on)),
                    Some(OptionValue::Choice(names, now)) => {
                        let next = (now + 1) % names.len().max(1);
                        self.set_value(at, OptionValue::Choice(names, next));
                    }
                    Some(OptionValue::Text(_) | OptionValue::Says(_)) | None => {}
                }
            }
            Part::OptionName(at, name) => {
                if let Some(OptionValue::Choice(names, _)) = self.options_now().get(at).map(|option| option.value.clone()) {
                    self.set_value(at, OptionValue::Choice(names, name));
                }
            }
            Part::Copy => {
                if let Some(download) = self.chosen_type().and_then(|one| one.download.as_ref()) {
                    let commands = download.commands.clone();
                    self.events.push(ProjectFormEvent::CopyCommands(commands));
                }
            }
            Part::Output => self.events.push(ProjectFormEvent::ShowOutput),
            Part::Cancel if self.progress.is_some() => self.events.push(ProjectFormEvent::Stop),
            Part::Cancel => self.events.push(ProjectFormEvent::Close),
            Part::Create => self.create(),
            Part::Search | Part::Name | Part::Word | Part::Folder => {}
        }
    }

    /// What Tab goes through, in this order.
    fn stops(&self) -> Vec<Part> {
        if self.language.is_none() {
            return vec![Part::Search, Part::Cancel, Part::Close];
        }
        if self.progress.is_some() {
            return vec![Part::Cancel, Part::Output];
        }
        let mut stops = vec![Part::Name, Part::Word, Part::Folder, Part::Browse];
        stops.retain(|part| *part != Part::Word || self.shows_word());
        let has = |part: Part| self.places(self.bounds).parts.iter().any(|(there, _)| *there == part);
        stops.extend([Part::Instead, Part::GetTool, Part::More].into_iter().filter(|part| has(*part)));
        if self.more {
            let can_be_set = |option: &ProjectOption| !matches!(option.value, OptionValue::Says(_));
            stops.extend(self.options_now().into_iter().enumerate().filter(|(_, option)| can_be_set(option)).map(|(at, _)| Part::Option(at)));
        }
        stops.extend([Part::Copy, Part::Output].into_iter().filter(|part| has(*part)));
        stops.push(Part::Cancel);
        if self.can_create() {
            stops.push(Part::Create);
        }
        stops.extend([Part::Close, Part::Back, Part::Type(self.chosen)]);
        stops
    }

    fn tab(&mut self, by: isize) {
        let stops = self.stops();
        let now = stops.iter().position(|part| *part == self.has_keyboard).unwrap_or(0) as isize;
        self.give_keyboard(stops[(now + by).rem_euclid(stops.len() as isize) as usize]);
        match self.has_keyboard {
            Part::Name => self.name.select_all(),
            Part::Word => self.word.select_all(),
            Part::Folder => self.folder.select_all(),
            Part::Type(_) => self.reveal = true,
            _ => {}
        }
    }

    /// Whoever takes the word away and goes on has the one that is made from the name again.
    fn give_keyboard(&mut self, part: Part) {
        let was = std::mem::replace(&mut self.has_keyboard, part);
        if was == Part::Word && part != Part::Word && self.word().is_empty() {
            self.word_is_own = false;
            self.follow_name();
            self.changed();
        }
    }

    /// The next row or type in this direction. In a grid with groups that is the nearest one.
    fn step(&mut self, by: Vec2) {
        let places = self.places(self.bounds);
        let is_first_page = self.language.is_none();
        let now = if is_first_page { self.at } else { Some(self.chosen) };
        let one = |part: &Part| match part {
            Part::Row(at) if is_first_page => Some(*at),
            Part::Type(at) if !is_first_page => Some(*at),
            _ => None,
        };
        let all: Vec<_> = places.parts.iter().filter_map(|(part, area)| Some((one(part)?, area.center()))).collect();
        let Some(from) = now.and_then(|now| all.iter().find(|(at, _)| *at == now)) else {
            // Nothing is lit yet, so any arrow begins with the first.
            self.light(0);
            return;
        };
        let near = all.iter().filter_map(|(at, middle)| {
            let way = *middle - from.1;
            let (along, aside) = if by.x == 0.0 { (way.y * by.y, way.x.abs()) } else { (way.x * by.x, way.y.abs()) };
            // To the side only within the row.
            (along > 1.0 && (by.x == 0.0 || aside < 1.0)).then_some((at, along + aside * 0.01))
        });
        let next = near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(at, _)| *at);
        // At the end of a row the arrows go on in the next one. Where there is no other row, up and down go to the one beside, since
        // left and right belong to the caret while a name is typed.
        let next = next.or_else(|| {
            let now = now? as f32 + by.x + by.y;
            (now >= 0.0 && (now as usize) < all.len()).then_some(now as usize)
        });
        if let Some(next) = next {
            self.light(next);
        }
    }

    fn light(&mut self, at: usize) {
        if self.language.is_some() {
            self.choose(at);
            if matches!(self.has_keyboard, Part::Type(_)) {
                self.has_keyboard = Part::Type(at);
            }
        } else if at < self.found.len() {
            self.at = Some(at);
            self.reveal = true;
        }
    }

    /// Hands an event to the line that has the keyboard, or `part` if it is one. Whether it took it.
    fn ask_field(&mut self, ctx: &mut EventCtx, event: &Event, part: Part) -> bool {
        let Some(area) = self.places(ctx.bounds).area_of(part) else { return false };
        let field = match part {
            Part::Search => &mut self.search,
            Part::Name => &mut self.name,
            Part::Word => &mut self.word,
            Part::Folder => &mut self.folder,
            _ => {
                let Some(id) = self.line_of(part).map(str::to_owned) else { return false };
                let Some(line) = self.lines.get_mut(&id) else { return false };
                line
            }
        };
        let mut child = ctx.nested(area);
        field.event(&mut child, event);
        let is_other = child.take_actions().contains(&Action::Changed);
        let took_it = child.consumed();
        let text = is_other.then(|| field.text().to_owned());
        ctx.absorb(child);
        if let Some(text) = text {
            match part {
                Part::Option(at) => self.set_value(at, OptionValue::Text(text)),
                Part::Search => {
                    self.scroll = 0.0;
                    self.look();
                }
                Part::Name | Part::Word => {
                    self.word_is_own |= part == Part::Word;
                    self.follow_name();
                    self.changed();
                }
                _ => {
                    self.folder_is_own = true;
                    self.changed();
                }
            }
        }
        took_it
    }

    /// The line of an option that is a text.
    fn line_of(&self, part: Part) -> Option<&str> {
        let Part::Option(at) = part else { return None };
        let option = *self.options_now().get(at)?;
        matches!(option.value, OptionValue::Text(_)).then_some(option.id.as_str())
    }

    fn is_field(&self, part: Part) -> bool {
        matches!(part, Part::Search | Part::Name | Part::Word | Part::Folder) || self.line_of(part).is_some()
    }

    fn key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) -> bool {
        let held = event.modifiers;
        let part = self.has_keyboard;
        let is_first_page = self.language.is_none();
        let is_empty = is_first_page && !self.is_searching();
        match key {
            Key::Tab if !held.control && !held.alt => self.tab(if held.shift { -1 } else { 1 }),
            Key::Escape if self.progress.is_some() => {}
            Key::Escape if is_first_page && self.is_searching() => {
                self.search.set_text("");
                self.look();
            }
            Key::Escape if is_first_page => self.events.push(ProjectFormEvent::Close),
            Key::Escape => self.back(),
            Key::Left if held.alt && !is_first_page && self.progress.is_none() => self.back(),
            Key::Enter | Key::KeypadEnter => match part {
                Part::Search => {
                    if let Some(at) = self.at {
                        self.press(Part::Row(at));
                    }
                }
                Part::Name | Part::Word | Part::Folder | Part::Type(_) | Part::Option(_) => self.create(),
                _ => self.press(part),
            },
            Key::Space if !self.is_field(part) => self.press(part),
            _ if held.control || held.alt || self.progress.is_some() => return self.ask_field(ctx, event, part),
            // A line of text has no use for them, so they go through the list from there.
            Key::Up if matches!(part, Part::Search | Part::Name | Part::Type(_)) => self.step(-Vec2::Y),
            Key::Down if matches!(part, Part::Search | Part::Name | Part::Type(_)) => self.step(Vec2::Y),
            Key::Left if matches!(part, Part::Type(_)) || part == Part::Search && is_empty => self.step(-Vec2::X),
            Key::Right if matches!(part, Part::Type(_)) || part == Part::Search && is_empty => self.step(Vec2::X),
            _ => return self.ask_field(ctx, event, part),
        }
        true
    }

    fn part_at(&self, at: Vec2) -> Option<Part> {
        self.places(self.bounds).part_at(at).filter(|part| self.is_free(*part))
    }

    fn is_free(&self, part: Part) -> bool {
        let is_free = self.progress.is_none() || matches!(part, Part::Cancel | Part::Output);
        is_free && (part != Part::Create || self.can_create())
    }

    fn on_pointer(&mut self, ctx: &mut EventCtx, event: &Event, pointer: &Pointer) -> bool {
        let at = pointer.position;
        let before = self.pointer.replace(at);
        let places = self.places(self.bounds);
        let part_at = |at: Vec2| places.part_at(at).filter(|part| self.is_free(*part));
        let (was, part) = (before.and_then(part_at), part_at(at));
        match pointer.phase {
            Phase::Move => {
                let field = self.armed.filter(|part| self.is_field(*part)).or(part.filter(|part| self.is_field(*part)));
                if let Some(field) = field {
                    self.ask_field(ctx, event, field);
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
                if self.is_field(part) {
                    self.give_keyboard(part);
                    self.ask_field(ctx, event, part);
                }
                true
            }
            Phase::Down => false,
            Phase::Up | Phase::Cancel => {
                let Some(armed) = self.armed.take() else { return false };
                if self.is_field(armed) {
                    self.ask_field(ctx, event, armed);
                } else if pointer.phase == Phase::Up && part == Some(armed) {
                    self.press(armed);
                }
                true
            }
        }
    }

    fn most(&self, places: &Places) -> f32 {
        (places.content - places.list.height).max(0.0)
    }
}

impl Widget for ProjectForm {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(self.node(bounds))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        for field in [&mut self.search, &mut self.name, &mut self.word, &mut self.folder].into_iter().chain(self.lines.values_mut()) {
            field.theme_changed(theme);
        }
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
                let most = self.most(&places);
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
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } if ctx.focused && self.progress.is_none() => {
                self.ask_field(ctx, event, self.has_keyboard)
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
        let reached = self.progress.is_none().then_some(self.has_keyboard);
        let ids: Vec<_> = (0..self.options_now().len()).filter_map(|at| Some((Part::Option(at), self.line_of(Part::Option(at))?.to_owned()))).collect();
        for (part, field) in [(Part::Search, &mut self.search), (Part::Name, &mut self.name), (Part::Word, &mut self.word), (Part::Folder, &mut self.folder)] {
            if let Some(area) = places.area_of(part) {
                ctx.forward_to(area, reached == Some(part), |child| field.tick(child, dt));
            }
        }
        for (part, id) in ids {
            if let Some((area, line)) = places.area_of(part).zip(self.lines.get_mut(&id)) {
                ctx.forward_to(area, reached == Some(part), |child| line.tick(child, dt));
            }
        }
        let (was, most) = (self.scroll, self.most(&places));
        if std::mem::take(&mut self.reveal) {
            let lit = if self.language.is_some() { Some(Part::Type(self.chosen)) } else { self.at.map(Part::Row) };
            if let Some(area) = lit.and_then(|part| places.area_of(part)) {
                let above = (places.list.y + draw::HEADING - area.y).max(0.0);
                let below = (area.bottom() - places.list.bottom()).max(0.0);
                self.scroll += below - above;
            }
        }
        self.scroll = self.scroll.clamp(0.0, most);
        if self.glide.step(&mut self.scroll, most, dt) {
            ctx.request_smooth();
        }
        if self.scroll != was {
            ctx.redraw();
        }
        if self.progress.as_ref().is_some_and(|progress| progress.share.is_none()) {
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
        self.progress.is_none() && self.is_field(self.has_keyboard)
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let part = self.part_at(point)?;
        let area = self.places(bounds).area_of(part)?;
        match part {
            Part::Search => self.search.cursor(area, point),
            _ if self.is_field(part) => Some(Cursor::Text),
            Part::Option(at) if matches!(self.options_now().get(at)?.value, OptionValue::Says(_)) => None,
            _ => Some(Cursor::Pointer),
        }
    }

    fn tooltip_at(&self, _bounds: Rect, point: Vec2) -> Option<String> {
        Some(
            match self.part_at(point)? {
                Part::Close => "Close",
                Part::Back => "Back (Esc)",
                Part::Copy => "Copy Commands",
                Part::Word => "Used for the folder, the files and the namespace",
                _ => return None,
            }
            .to_owned(),
        )
    }
}
