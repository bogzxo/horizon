//! Clips that a model takes from other files. They stand in a list beside it: `figure.glb` has `figure.clips.hor`.
//!
//! ```text
//! let clips = {
//!     clips: [
//!         {
//!             name: "swim",
//!             file: "animations/swim-fwd.glb",
//!             from: "Swim_Fwd",
//!             way: "in_place",
//!             hold_feet: true,
//!             part: [0.2, 1.4],
//!         },
//!     ],
//!     events: [{ clip: "swim", name: "stroke", time: 0.6 }],
//! };
//! ```
//!
//! `part` cuts out what is between two moments, in seconds. Without it the clip is taken whole. `[1.4, 0.2]` plays the same
//! part backwards, so that somebody who lies down in the file gets up.
//!
//! `events` gives names to moments of clips, also of those that the model brings itself. Whenever a clip comes past one, scripts
//! are told, see [`AnimationEvents3D`](crate::components3d::AnimationEvents3D). `time` is in seconds from where the clip begins.
//!
//! They are carried over to the skeleton of the model while it is cooked, so a game only sees one model with more clips. The
//! file stays as it was downloaded, and a clip is made anew when the model or the file changes.

use std::collections::HashMap;

use horizon_hidl::Value;
use horizon_motion::{Body, Carry, Mapping, Motion, Way, carry_over, moved_bones};

use crate::components3d::ClipEvent3D;
use crate::render3d::nanite::mesh3d::import::{ImportFiles, ImportedModel};
use crate::rig3d::{self, RigFile};

/// Goes up when clips are carried over in another way, so that a model with a list is cooked anew. In 2 hands are held on the
/// ground as well as feet. In 3 bones are known by where they lie as well, and limbs beside the body hang on it. In 4 the file
/// of a clip can have a rig beside it. In 5 a foot with its heel up stands on its toes. In 6 the bones of a face come along.
pub(super) const CARRIED: u32 = 6;
/// What the declaration in the file is called.
const NAME: &str = "clips";
const MOST_CLIPS: usize = 1000;
const MOST_EVENTS: usize = 10000;
const MOST_BYTES: usize = 4 << 20;

/// One clip of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct TakenClip {
    /// What scripts and [`Animator3D`](crate::components3d::Animator3D) call it.
    pub name: String,
    /// Where it is from, as a path in the project.
    pub file: String,
    /// Its name in that file. Empty for the first one.
    pub from: String,
    pub how: Carry,
}

/// The list beside a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipList {
    pub clips: Vec<TakenClip>,
    pub events: Vec<ClipEvent3D>,
}

/// Where the list of a model lies, or would.
pub fn list_of(model: &str) -> String {
    let (folder, file) = model.rsplit_once('/').map_or(("", model), |(folder, file)| (folder, file));
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if folder.is_empty() { format!("{stem}.clips.hor") } else { format!("{folder}/{stem}.clips.hor") }
}

impl ClipList {
    pub fn read(text: &str) -> Result<Self, String> {
        if text.len() > MOST_BYTES {
            return Err("it is larger than 4 MB".into());
        }
        let value = horizon_hidl::read_data(NAME, text).map_err(|e| format!("line {}: {e}", e.line))?;
        let all = fields(&value, "the list")?;
        only(all, &["clips", "events"], "the list")?;
        let mut list = Self::default();
        for (number, entry) in items(all, "clips")?.iter().enumerate() {
            let what = format!("clip {}", number + 1);
            let entry = fields(entry, &what)?;
            only(entry, &["name", "file", "from", "way", "hold_feet", "part"], &what)?;
            let name = text_of(entry, "name", &what)?.ok_or_else(|| format!("{what} has no name"))?;
            let file = text_of(entry, "file", &what)?.ok_or_else(|| format!("{what} has no file"))?;
            let way = match text_of(entry, "way", &what)?.as_deref() {
                None | Some("in_place") => Way::InPlace,
                Some("root") => Way::Root,
                Some(other) => return Err(format!("{what} has the way {other}. It can be in_place or root")),
            };
            let feet = match find(entry, "hold_feet") {
                None => true,
                Some(Value::Bool(feet)) => *feet,
                Some(_) => return Err(format!("{what}: hold_feet is true or false")),
            };
            let part = match find(entry, "part") {
                None => None,
                Some(Value::Array(times)) => match times[..] {
                    [Value::Number(start), Value::Number(end)] if start >= 0.0 && end >= 0.0 && end != start => Some([start as f32, end as f32]),
                    _ => return Err(format!("{what}: part is where it begins and where it ends, in seconds")),
                },
                Some(_) => return Err(format!("{what}: part is where it begins and where it ends, in seconds")),
            };
            if list.clips.iter().any(|clip| clip.name == name) {
                return Err(format!("two clips are called {name}"));
            }
            let from = text_of(entry, "from", &what)?.unwrap_or_default();
            list.clips.push(TakenClip { name, file, from, how: Carry { way, feet, part, ..Carry::default() } });
        }
        if list.clips.len() > MOST_CLIPS {
            return Err(format!("it has more than {MOST_CLIPS} clips"));
        }
        for (number, entry) in items(all, "events")?.iter().enumerate() {
            let what = format!("event {}", number + 1);
            let entry = fields(entry, &what)?;
            only(entry, &["clip", "name", "time"], &what)?;
            let clip = text_of(entry, "clip", &what)?.ok_or_else(|| format!("{what} has no clip"))?;
            let name = text_of(entry, "name", &what)?.ok_or_else(|| format!("{what} has no name"))?;
            let time = match find(entry, "time") {
                Some(Value::Number(time)) if *time >= 0.0 && time.is_finite() => *time as f32,
                _ => return Err(format!("{what}: time says when it is, in seconds from where the clip begins")),
            };
            list.events.push(ClipEvent3D { clip, name, time });
        }
        if list.events.len() > MOST_EVENTS {
            return Err(format!("it has more than {MOST_EVENTS} events"));
        }
        Ok(list)
    }

    pub fn write(&self) -> Result<String, String> {
        let text = |text: &str| Value::String(text.into());
        // 0.7 and not 0.699999988079071.
        let digits = |time: f32| Value::Number(time.to_string().parse().unwrap_or(time as f64));
        let clip = |clip: &TakenClip| {
            let way = if clip.how.way == Way::Root { "root" } else { "in_place" };
            let mut fields = vec![
                ("name".into(), text(&clip.name)),
                ("file".into(), text(&clip.file)),
                ("from".into(), text(&clip.from)),
                ("way".into(), text(way)),
                ("hold_feet".into(), Value::Bool(clip.how.feet)),
            ];
            fields.extend(clip.how.part.map(|part| ("part".into(), Value::Array(part.map(digits).to_vec()))));
            Value::Object(fields)
        };
        let mut all = vec![("clips".to_string(), Value::Array(self.clips.iter().map(clip).collect()))];
        if !self.events.is_empty() {
            let event = |event: &ClipEvent3D| {
                let ClipEvent3D { clip, name, time } = event;
                Value::Object(vec![("clip".into(), text(clip)), ("name".into(), text(name)), ("time".into(), digits(*time))])
            };
            all.push(("events".into(), Value::Array(self.events.iter().map(event).collect())));
        }
        horizon_hidl::write_data(NAME, &Value::Object(all)).map_err(|e| e.to_string())
    }
}

fn fields<'a>(value: &'a Value, what: &str) -> Result<&'a [(String, Value)], String> {
    match value {
        Value::Object(fields) => Ok(fields),
        _ => Err(format!("{what} is not in braces")),
    }
}

fn find<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields.iter().find(|(key, _)| key == name).map(|(_, value)| value)
}

fn items<'a>(fields: &'a [(String, Value)], name: &str) -> Result<&'a [Value], String> {
    match find(fields, name) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(format!("{name} is a list in square brackets")),
    }
}

fn text_of(fields: &[(String, Value)], name: &str, what: &str) -> Result<Option<String>, String> {
    match find(fields, name) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("{what}: {name} is a text in quotes")),
    }
}

fn only(fields: &[(String, Value)], known: &[&str], what: &str) -> Result<(), String> {
    match fields.iter().find(|(key, _)| !known.contains(&key.as_str())) {
        Some((key, _)) => Err(format!("{what} has a field {key} that nobody knows. There are {}", known.join(", "))),
        None => Ok(()),
    }
}

/// Files as a clip sees them, which lies in another folder than the model.
struct Beside<'a> {
    files: &'a dyn ImportFiles,
    folder: &'a str,
}

impl ImportFiles for Beside<'_> {
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        self.files.read(path)
    }
    fn folder(&self) -> &str {
        self.folder
    }
}

/// The humanoid bones of a file with clips. It can have a rig beside it like a model. Without one, what somebody mapped for the
/// model counts if the file has bones of the same names and its own names don't say enough.
pub fn bones_of(motion: &Motion, own: &RigFile, model: &RigFile) -> Body {
    let body = Mapping::of(&motion.rig, &own.bones).body;
    if body.missing().is_empty() || !own.bones.is_empty() || model.bones.is_empty() {
        return body;
    }
    let other = Mapping::of(&motion.rig, &model.bones).body;
    if other.missing().len() < body.missing().len() { other } else { body }
}

/// Gives a model the clips of its list, and says what events those and its own have. `rig` is what somebody changed about the
/// model by hand. What is wrong with a clip or an event is a warning, and the model comes without it.
pub(super) fn add_clips(model: &mut ImportedModel, rig: &RigFile, list: &str, files: &dyn ImportFiles) -> Vec<ClipEvent3D> {
    let bytes = match files.read(list) {
        Ok(bytes) => bytes,
        Err(error) => {
            model.warnings.push(format!("{list} can't be read: {error}"));
            return vec![];
        }
    };
    let read = String::from_utf8(bytes).map_err(|_| "it is no text".to_string()).and_then(|text| ClipList::read(&text));
    let read = match read {
        Ok(read) => read,
        Err(message) => {
            model.warnings.push(format!("{list}: {message}. The model comes without its clips."));
            return vec![];
        }
    };
    let bare = ImportedModel { nodes: model.nodes.clone(), skins: model.skins.clone(), ..ImportedModel::default() };
    let to = Motion::of_model(bare, &rig.bones);
    let own = Mapping::of(&to.rig, &rig.bones).body;
    // The same is wrong with many of them at once if the figure itself isn't known.
    let mut missing: Vec<(String, Vec<&str>)> = vec![];
    // Many clips can be in one file.
    let mut open: HashMap<&str, Result<(Motion, Body), String>> = HashMap::new();
    for clip in &read.clips {
        let motion = open.entry(&clip.file).or_insert_with(|| {
            let bytes = files.read(&clip.file).map_err(|error| format!("{} can't be read: {error}", clip.file))?;
            let folder = clip.file.rsplit_once('/').map_or("", |(folder, _)| folder);
            let beside = rig3d::file_of(&clip.file);
            let theirs = rig3d::read_beside(&beside, files).map_err(|message| format!("{beside}: {message}"))?;
            let motion = horizon_motion::read(&clip.file, &bytes, &Beside { files, folder }, &theirs.bones);
            let motion = motion.map_err(|error| error.to_string())?;
            let body = bones_of(&motion, &theirs, rig);
            Ok((motion, body))
        });
        let made = motion.as_ref().map_err(Clone::clone).and_then(|(motion, body)| {
            let from = motion.rig.clips.iter().find(|from| clip.from.is_empty() || from.name == clip.from);
            let from = from.ok_or_else(|| format!("{} has no clip {}", clip.file, clip.from))?;
            let made = carry_over(motion, body, from, &to, &own, &clip.how).map_err(|error| error.to_string())?;
            Ok((made, moved_bones(motion, body, from, &to, &own).says(usize::MAX)))
        });
        match made {
            Ok((mut made, lost)) => {
                model.warnings.extend(lost.map(|lost| format!("The clip {} from {}: {lost}.", clip.name, clip.file)));
                made.name.clone_from(&clip.name);
                // One of the list counts for more than one of the model.
                model.clips.retain(|own| own.name != made.name);
                model.clips.push(made);
            }
            Err(message) => match missing.iter_mut().find(|(other, _)| *other == message) {
                Some((_, names)) => names.push(&clip.name),
                None => missing.push((message, vec![&clip.name])),
            },
        }
    }
    for (message, names) in missing {
        let which = if let [name] = names[..] { format!("The clip {name} is") } else { format!("The clips {} are", names.join(", ")) };
        model.warnings.push(format!("{which} missing: {message}."));
    }
    let mut events = read.events;
    events.retain(|event| {
        let ClipEvent3D { clip, name, time } = event;
        let wrong = match model.clips.iter().find(|own| own.name == *clip) {
            None => format!("there is no clip {clip}"),
            Some(own) if *time > own.seconds => format!("{clip} is over after {:.2} s", own.seconds),
            Some(_) => return true,
        };
        model.warnings.push(format!("The event {name} at {time} s is missing: {wrong}."));
        false
    });
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_written_and_read() {
        let list = ClipList {
            clips: vec![
                TakenClip {
                    name: "swim".into(),
                    file: "animations/swim \"fast\".glb".into(),
                    from: "Swim_Fwd".into(),
                    how: Carry::default(),
                },
                TakenClip {
                    name: "dive".into(),
                    file: "dive.fbx".into(),
                    from: String::new(),
                    how: Carry { way: Way::Root, feet: false, part: Some([1.25, 0.7]), ..Carry::default() },
                },
            ],
            events: vec![],
        };
        let text = list.write().unwrap();
        assert!(!text.contains("events"), "nobody has to read of what isn't there: {text}");
        let events = [("swim", "stroke", 0.6), ("Walk", "step", 0.0)];
        let events = events.map(|(clip, name, time)| ClipEvent3D { clip: clip.into(), name: name.into(), time });
        let list = ClipList { events: events.to_vec(), ..list };
        let text = list.write().unwrap();
        assert_eq!(ClipList::read(&text), Ok(list), "{text}");
        assert!(text.contains("0.7") && !text.contains("0.69"), "{text}");
        assert_eq!(list_of("models/hero.v2.glb"), "models/hero.v2.clips.hor");
        assert_eq!(list_of("hero.glb"), "hero.clips.hor");
    }

    #[test]
    fn a_wrong_list_says_what_is_wrong() {
        let says = |text: &str| ClipList::read(&format!("let clips = {text};")).unwrap_err();
        for (text, wanted) in [
            ("[]", "the list is not in braces"),
            ("{ clip: [] }", "the list has a field clip that nobody knows. There are clips, events"),
            ("{ clips: [{ file: \"a.glb\" }] }", "clip 1 has no name"),
            ("{ clips: [{ name: \"a\", file: 3 }] }", "clip 1: file is a text in quotes"),
            ("{ clips: [{ name: \"a\", file: \"a\", way: \"up\" }] }", "clip 1 has the way up. It can be in_place or root"),
            (
                "{ clips: [{ name: \"a\", file: \"a\", part: [2, 2] }] }",
                "clip 1: part is where it begins and where it ends, in seconds",
            ),
            ("{ clips: [{ name: \"a\", file: \"a\" }, { name: \"a\", file: \"b\" }] }", "two clips are called a"),
            ("{ events: [{ name: \"a\", time: 1 }] }", "event 1 has no clip"),
            (
                "{ events: [{ clip: \"a\", name: \"a\", time: -1 }] }",
                "event 1: time says when it is, in seconds from where the clip begins",
            ),
        ] {
            assert_eq!(says(text), wanted);
        }
        assert!(ClipList::read("let clips = {\n  clips: [\n").unwrap_err().starts_with("line "));
    }
}
