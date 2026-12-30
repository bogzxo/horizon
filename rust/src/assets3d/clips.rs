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
use crate::render3d::nanite::mesh3d::rig::{Between, Clip, Keys, Rig, Track};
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
            return Err("exceeds 4 MB".into());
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
                Some(other) => return Err(format!("{what}: invalid root motion mode {other}. Use in_place or root")),
            };
            let feet = match find(entry, "hold_feet") {
                None => true,
                Some(Value::Bool(feet)) => *feet,
                Some(_) => return Err(format!("{what}: hold_feet must be true or false")),
            };
            let part = match find(entry, "part") {
                None => None,
                Some(Value::Array(times)) => match times[..] {
                    [Value::Number(start), Value::Number(end)] if start >= 0.0 && end >= 0.0 && end != start => Some([start as f32, end as f32]),
                    _ => return Err(format!("{what}: part must be the start and end time in seconds")),
                },
                Some(_) => return Err(format!("{what}: part must be the start and end time in seconds")),
            };
            if list.clips.iter().any(|clip| clip.name == name) {
                return Err(format!("duplicate clip name {name}"));
            }
            let from = text_of(entry, "from", &what)?.unwrap_or_default();
            list.clips.push(TakenClip { name, file, from, how: Carry { way, feet, part, ..Carry::default() } });
        }
        if list.clips.len() > MOST_CLIPS {
            return Err(format!("more than {MOST_CLIPS} clips"));
        }
        for (number, entry) in items(all, "events")?.iter().enumerate() {
            let what = format!("event {}", number + 1);
            let entry = fields(entry, &what)?;
            only(entry, &["clip", "name", "time"], &what)?;
            let clip = text_of(entry, "clip", &what)?.ok_or_else(|| format!("{what} has no clip"))?;
            let name = text_of(entry, "name", &what)?.ok_or_else(|| format!("{what} has no name"))?;
            let time = match find(entry, "time") {
                Some(Value::Number(time)) if *time >= 0.0 && time.is_finite() => *time as f32,
                _ => return Err(format!("{what}: time must be the seconds since the start of the clip")),
            };
            list.events.push(ClipEvent3D { clip, name, time });
        }
        if list.events.len() > MOST_EVENTS {
            return Err(format!("more than {MOST_EVENTS} events"));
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
        _ => Err(format!("{what} must be in braces")),
    }
}

fn find<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields.iter().find(|(key, _)| key == name).map(|(_, value)| value)
}

fn items<'a>(fields: &'a [(String, Value)], name: &str) -> Result<&'a [Value], String> {
    match find(fields, name) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(format!("{name} must be a list in square brackets")),
    }
}

fn text_of(fields: &[(String, Value)], name: &str, what: &str) -> Result<Option<String>, String> {
    match find(fields, name) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("{what}: {name} must be text in quotes")),
    }
}

fn only(fields: &[(String, Value)], known: &[&str], what: &str) -> Result<(), String> {
    match fields.iter().find(|(key, _)| !known.contains(&key.as_str())) {
        Some((key, _)) => Err(format!("{what}: unknown field {key}. Available: {}", known.join(", "))),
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
            model.warnings.push(format!("Can't read {list}: {error}"));
            return vec![];
        }
    };
    let read = String::from_utf8(bytes).map_err(|_| "not a text file".to_string()).and_then(|text| ClipList::read(&text));
    let read = match read {
        Ok(read) => read,
        Err(message) => {
            model.warnings.push(format!("{list}: {message}. The model is loaded without its clips."));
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
            let bytes = files.read(&clip.file).map_err(|error| format!("Can't read {}: {error}", clip.file))?;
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
            let shapes_only = !from.tracks.is_empty() && from.tracks.iter().all(|(_, track)| matches!(track, Track::Morph { .. }));
            let [start, end] = clip.how.part.map_or([0.0, from.seconds], |part| part.map(|t| t.clamp(0.0, from.seconds)));
            let mut made = if shapes_only {
                Clip { name: from.name.clone(), seconds: (end - start).abs(), tracks: vec![] }
            } else {
                carry_over(motion, body, from, &to, &own, &clip.how).map_err(|error| error.to_string())?
            };
            if clip.how.part.is_some() && made.seconds <= 0.0 {
                return Err("the selected range contains no animation".into());
            }
            let lost = carry_shapes(model, &motion.rig, from, &mut made, clip.how.part.map(|_| [start, end]));
            if shapes_only && made.tracks.is_empty() {
                return Err(lost.join(", "));
            }
            let bones = (!shapes_only).then(|| moved_bones(motion, body, from, &to, &own).says(usize::MAX));
            Ok((made, bones, lost))
        });
        match made {
            Ok((mut made, bones, lost)) => {
                model.warnings.extend(bones.into_iter().flatten().chain(lost).map(|lost| format!("The clip {} from {}: {lost}.", clip.name, clip.file)));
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
            None => format!("clip {clip} not found"),
            Some(own) if *time > own.seconds => format!("{clip} ends at {:.2} s", own.seconds),
            Some(_) => return true,
        };
        model.warnings.push(format!("The event {name} at {time} s is missing: {wrong}."));
        false
    });
    events
}

/// Shape channels follow a named target, independent of the skeleton's retargeting map.
fn carry_shapes(model: &ImportedModel, source: &Rig, from: &Clip, into: &mut Clip, range: Option<[f32; 2]>) -> Vec<String> {
    let mut lost = Vec::new();
    for (joint, track) in &from.tracks {
        let Track::Morph { name, keys } = track else { continue };
        let from_name = source.joints.get(*joint as usize).map(|joint| joint.name.as_str());
        let mut matching = model.nodes.iter().enumerate().filter(|(_, node)| {
            node.mesh.and_then(|mesh| model.meshes.get(mesh)).is_some_and(|mesh| mesh.mesh.morphs.iter().any(|key| key.name == *name))
        });
        let Some(first) = matching.next() else {
            lost.push(format!("the model has no shape key {name:?}"));
            continue;
        };
        let mut matching = std::iter::once(first).chain(matching);
        let mut same_name = matching.clone().filter(|(_, node)| Some(node.name.as_str()) == from_name);
        let exact = same_name.next().filter(|_| same_name.next().is_none());
        let Some((node, _)) = exact.or_else(|| matching.next().filter(|_| matching.next().is_none())) else {
            lost.push(format!("shape key {name:?} matches several nodes"));
            continue;
        };
        let node = node as u32;
        if into.tracks.iter().any(|(part, key)| *part == node && matches!(key, Track::Morph { name: own, .. } if own == name)) {
            lost.push(format!("more than one channel matches shape key {name:?} on {}", model.nodes[node as usize].name));
            continue;
        }
        let keys = range.map_or_else(|| keys.clone(), |range| cut_shapes(keys, range));
        into.tracks.push((node, Track::Morph { name: name.clone(), keys }));
    }
    lost
}

fn cut_shapes(keys: &Keys<f32>, [start, end]: [f32; 2]) -> Keys<f32> {
    let (low, high) = (start.min(end), start.max(end));
    let mut moments = vec![low];
    moments.extend(keys.times.iter().copied().filter(|time| *time > low && *time < high));
    moments.push(high);
    let reversed = start > end;
    if reversed {
        moments.reverse();
    }
    let times = moments.iter().map(|time| (time - start).abs()).collect();
    let values = moments.iter().enumerate().flat_map(|(number, &time)| {
        let sample = if keys.between == Between::Step && reversed {
            moments.get(number + 1).map_or(time, |next| (time + next) * 0.5)
        } else {
            time
        };
        let value = keys.at_time(sample).unwrap_or(0.0);
        if keys.between == Between::Cubic {
            let direction = if reversed { -1.0 } else { 1.0 };
            [
                tangent_at(keys, time, !reversed) * direction,
                value,
                tangent_at(keys, time, reversed) * direction,
            ].into_iter().take(3)
        } else {
            [value, 0.0, 0.0].into_iter().take(1)
        }
    }).collect();
    Keys { between: keys.between, times, values }
}

/// Derivative at a cut through a Hermite segment, or the appropriate incoming or outgoing tangent at a key.
fn tangent_at(keys: &Keys<f32>, time: f32, arriving: bool) -> f32 {
    let next = keys.times.partition_point(|key| *key < time || (!arriving && *key == time));
    let Some(before) = next.checked_sub(1).filter(|_| next < keys.times.len()) else { return 0.0 };
    let duration = keys.times[next] - keys.times[before];
    let t = (time - keys.times[before]) / duration;
    let a = keys.values[before * 3 + 1];
    let b = keys.values[next * 3 + 1];
    let leaving = keys.values[before * 3 + 2];
    let reaching = keys.values[next * 3];
    let t2 = t * t;
    (6.0 * t2 - 6.0 * t) * (a - b) / duration + (3.0 * t2 - 4.0 * t + 1.0) * leaving + (3.0 * t2 - 2.0 * t) * reaching
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversing_a_cut_shape_curve_keeps_the_cubic_values() {
        let keys = Keys {
            between: Between::Cubic,
            times: vec![0.0, 1.0, 2.0],
            values: vec![0.0, 0.0, 1.25, -0.5, 1.0, 0.25, -1.0, -0.5, 0.0],
        };
        let cut = cut_shapes(&keys, [1.75, 0.25]);
        assert_eq!(cut.times, [0.0, 0.75, 1.5]);
        for step in 0..=24 {
            let time = step as f32 / 16.0;
            let expected = keys.at_time(1.75 - time).unwrap();
            assert!((cut.at_time(time).unwrap() - expected).abs() <= 2e-6);
        }
    }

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
            ("[]", "the list must be in braces"),
            ("{ clip: [] }", "the list: unknown field clip. Available: clips, events"),
            ("{ clips: [{ file: \"a.glb\" }] }", "clip 1 has no name"),
            ("{ clips: [{ name: \"a\", file: 3 }] }", "clip 1: file must be text in quotes"),
            ("{ clips: [{ name: \"a\", file: \"a\", way: \"up\" }] }", "clip 1: invalid root motion mode up. Use in_place or root"),
            (
                "{ clips: [{ name: \"a\", file: \"a\", part: [2, 2] }] }",
                "clip 1: part must be the start and end time in seconds",
            ),
            ("{ clips: [{ name: \"a\", file: \"a\" }, { name: \"a\", file: \"b\" }] }", "duplicate clip name a"),
            ("{ events: [{ name: \"a\", time: 1 }] }", "event 1 has no clip"),
            (
                "{ events: [{ clip: \"a\", name: \"a\", time: -1 }] }",
                "event 1: time must be the seconds since the start of the clip",
            ),
        ] {
            assert_eq!(says(text), wanted);
        }
        assert!(ClipList::read("let clips = {\n  clips: [\n").unwrap_err().starts_with("line "));
    }
}
