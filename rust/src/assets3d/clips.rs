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
//! };
//! ```
//!
//! `part` cuts out what is between two moments, in seconds. Without it the clip is taken whole. `[1.4, 0.2]` plays the same
//! part backwards, so that somebody who lies down in the file gets up.
//!
//! They are carried over to the skeleton of the model while it is cooked, so a game only sees one model with more clips. The
//! file stays as it was downloaded, and a clip is made anew when the model or the file changes.

use std::collections::{BTreeMap, HashMap};

use horizon_hidl::Value;
use horizon_motion::{Body, Carry, Motion, Role, Way, carry_over};

use crate::render3d::nanite::mesh3d::import::{ImportFiles, ImportedModel};
use crate::render3d::nanite::mesh3d::rig::Rig;

/// Goes up when clips are carried over in another way, so that a model with a list is cooked anew. In 2 hands are held on the
/// ground as well as feet. In 3 bones are known by where they lie as well, and limbs beside the body hang on it. 4 is
/// for rig files beside clips. In 5 a foot with its heel up stands on its toes.
pub(super) const CARRIED: u32 = 5;
/// What the declaration in the file is called.
const NAME: &str = "clips";
const MOST_CLIPS: usize = 1000;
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

/// Bones that somebody matched by hand, for every file whose skeleton has these joints.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Matched {
    /// See [`skeleton_id`].
    pub skeleton: String,
    /// The names of the joints. One that is empty has nothing for this part of the body.
    pub bones: BTreeMap<Role, String>,
}

/// The list beside a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipList {
    pub clips: Vec<TakenClip>,
    pub matched: Vec<Matched>,
}

/// Where the list of a model lies, or would.
pub fn list_of(model: &str) -> String {
    let (folder, file) = model.rsplit_once('/').map_or(("", model), |(folder, file)| (folder, file));
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if folder.is_empty() { format!("{stem}.clips.hor") } else { format!("{folder}/{stem}.clips.hor") }
}

/// The same for two skeletons with the same joints in the same order, whatever their size.
pub fn skeleton_id(rig: &Rig) -> String {
    let mut hash = blake3::Hasher::new();
    for joint in &rig.joints {
        hash.update(joint.name.as_bytes());
        hash.update(&[0xff]);
        hash.update(&joint.parent.map_or(u32::MAX, |parent| parent).to_le_bytes());
    }
    hash.finalize().to_hex()[..16].to_string()
}

impl ClipList {
    pub fn read(text: &str) -> Result<Self, String> {
        if text.len() > MOST_BYTES {
            return Err("it is larger than 4 MB".into());
        }
        let value = horizon_hidl::read_data(NAME, text).map_err(|e| format!("line {}: {e}", e.line))?;
        let all = fields(&value, "the list")?;
        only(all, &["clips", "skeletons"], "the list")?;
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
        for (number, entry) in items(all, "skeletons")?.iter().enumerate() {
            let what = format!("skeleton {}", number + 1);
            let entry = fields(entry, &what)?;
            only(entry, &["joints", "bones"], &what)?;
            let skeleton = text_of(entry, "joints", &what)?.ok_or_else(|| format!("{what} doesn't say which one it is"))?;
            let mut bones = BTreeMap::new();
            for (role, joint) in find(entry, "bones").map_or(Ok(&[][..]), |bones| fields(bones, &what))? {
                let role = Role::of_id(role).ok_or_else(|| format!("{what}: nobody has a bone {role}"))?;
                let Value::String(joint) = joint else { return Err(format!("{what}: the name of a joint is a text")) };
                bones.insert(role, joint.clone());
            }
            list.matched.push(Matched { skeleton, bones });
        }
        Ok(list)
    }

    pub fn write(&self) -> Result<String, String> {
        let text = |text: &str| Value::String(text.into());
        let clip = |clip: &TakenClip| {
            let way = if clip.how.way == Way::Root { "root" } else { "in_place" };
            let mut fields = vec![
                ("name".into(), text(&clip.name)),
                ("file".into(), text(&clip.file)),
                ("from".into(), text(&clip.from)),
                ("way".into(), text(way)),
                ("hold_feet".into(), Value::Bool(clip.how.feet)),
            ];
            // 0.7 and not 0.699999988079071.
            let digits = |time: f32| Value::Number(time.to_string().parse().unwrap_or(time as f64));
            fields.extend(clip.how.part.map(|part| ("part".into(), Value::Array(part.map(digits).to_vec()))));
            Value::Object(fields)
        };
        let mut all = vec![("clips".to_string(), Value::Array(self.clips.iter().map(clip).collect()))];
        if !self.matched.is_empty() {
            let one = |matched: &Matched| {
                let bones = matched.bones.iter().map(|(role, joint)| (role.id(), text(joint))).collect();
                Value::Object(vec![("joints".into(), text(&matched.skeleton)), ("bones".into(), Value::Object(bones))])
            };
            all.push(("skeletons".into(), Value::Array(self.matched.iter().map(one).collect())));
        }
        horizon_hidl::write_data(NAME, &Value::Object(all)).map_err(|e| e.to_string())
    }

    /// What the joints of a skeleton are: by their names, and by hand where somebody said so. A joint that somebody named is
    /// nothing else any more, whatever its name says. Without a thigh of that name `RightLeg` is taken for one.
    pub fn body_of(&self, rig: &Rig) -> Body {
        let mut body = Body::of(rig);
        let id = skeleton_id(rig);
        let said: Vec<(Role, Option<u32>)> = self
            .matched
            .iter()
            .filter(|matched| matched.skeleton == id)
            .flat_map(|matched| &matched.bones)
            .map(|(role, name)| {
                let joint = rig.joints.iter().position(|joint| joint.name == *name).filter(|_| !name.is_empty());
                (*role, joint.map(|joint| joint as u32))
            })
            .collect();
        body.joints.retain(|role, joint| !said.iter().any(|(other, at)| other == role || *at == Some(*joint)));
        body.joints.extend(said.into_iter().filter_map(|(role, joint)| Some((role, joint?))));
        body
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

/// Gives a model the clips of its list. What is wrong with one of them is a warning, and the model comes without it.
pub(super) fn add_clips(model: &mut ImportedModel, list: &str, files: &dyn ImportFiles) {
    let bytes = match files.read(list) {
        Ok(bytes) => bytes,
        Err(error) => return model.warnings.push(format!("{list} can't be read: {error}")),
    };
    let read = String::from_utf8(bytes).map_err(|_| "it is no text".to_string()).and_then(|text| ClipList::read(&text));
    let read = match read {
        Ok(read) => read,
        Err(message) => return model.warnings.push(format!("{list}: {message}. The model comes without its clips.")),
    };
    let to = Motion::of_model(ImportedModel {
        nodes: model.nodes.clone(),
        skins: model.skins.clone(),
        ..ImportedModel::default()
    });
    let own = read.body_of(&to.rig);
    // The same is wrong with many of them at once if the figure itself isn't known.
    let mut missing: Vec<(String, Vec<&str>)> = vec![];
    // Many clips can be in one file.
    let mut open: HashMap<&str, Result<Motion, String>> = HashMap::new();
    for clip in &read.clips {
        let motion = open.entry(&clip.file).or_insert_with(|| {
            let bytes = files.read(&clip.file).map_err(|error| format!("{} can't be read: {error}", clip.file))?;
            let folder = clip.file.rsplit_once('/').map_or("", |(folder, _)| folder);
            horizon_motion::read(&clip.file, &bytes, &Beside { files, folder }).map_err(|error| error.to_string())
        });
        let made = motion.as_ref().map_err(Clone::clone).and_then(|motion| {
            let from = motion.rig.clips.iter().find(|from| clip.from.is_empty() || from.name == clip.from);
            let from = from.ok_or_else(|| format!("{} has no clip {}", clip.file, clip.from))?;
            carry_over(motion, &read.body_of(&motion.rig), from, &to, &own, &clip.how).map_err(|error| error.to_string())
        });
        match made {
            Ok(mut made) => {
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
}

#[cfg(test)]
mod tests {
    use horizon_motion::Side;

    use super::*;
    use crate::render3d::nanite::mesh3d::rig::{Joint, Placement};

    #[test]
    fn a_list_is_written_and_read() {
        let bones = [(Role::Hips, "Bone.001".to_string()), (Role::Head, String::new())];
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
            matched: vec![Matched { skeleton: "0123456789abcdef".into(), bones: bones.into_iter().collect() }],
        };
        let text = list.write().unwrap();
        assert_eq!(ClipList::read(&text), Ok(list), "{text}");
        assert!(text.contains("0.7") && !text.contains("0.69"), "{text}");
        assert_eq!(list_of("models/hero.v2.glb"), "models/hero.v2.clips.hor");
        assert_eq!(list_of("hero.glb"), "hero.clips.hor");
    }

    #[test]
    fn a_bone_that_somebody_named_is_nothing_else_any_more() {
        // Hips, and two legs below them. The right thigh has a name that says nothing.
        let names = ["Hips", "LeftUpLeg", "LeftLeg", "LeftFoot", "Thing", "RightLeg", "RightFoot"];
        let above = [None, Some(0), Some(1), Some(2), Some(0), Some(4), Some(5)];
        let joint = |(name, parent): (&str, Option<u32>)| Joint { name: name.into(), parent, rest: Placement::IDENTITY };
        let rig = Rig { joints: names.into_iter().zip(above).map(joint).collect(), ..Rig::default() };
        let [thigh, shin] = [Role::UpperLeg(Side::Right), Role::LowerLeg(Side::Right)];
        let body = |bones: &[(Role, &str)]| {
            let bones = bones.iter().map(|(role, name)| (*role, name.to_string())).collect();
            ClipList { matched: vec![Matched { skeleton: skeleton_id(&rig), bones }], ..ClipList::default() }.body_of(&rig)
        };
        assert_eq!([body(&[]).get(thigh), body(&[]).get(shin)], [Some(5), None], "the only leg there is");
        let said = body(&[(shin, "RightLeg")]);
        assert_eq!([said.get(thigh), said.get(shin)], [None, Some(5)]);
        let said = body(&[(shin, "RightLeg"), (thigh, "Thing")]);
        assert_eq!([said.get(thigh), said.get(shin), said.get(Role::Foot(Side::Right))], [Some(4), Some(5), Some(6)]);
        assert_eq!(body(&[(thigh, "")]).get(thigh), None);
    }

    #[test]
    fn a_wrong_list_says_what_is_wrong() {
        let says = |text: &str| ClipList::read(&format!("let clips = {text};")).unwrap_err();
        for (text, wanted) in [
            ("[]", "the list is not in braces"),
            ("{ clip: [] }", "the list has a field clip that nobody knows. There are clips, skeletons"),
            ("{ clips: [{ file: \"a.glb\" }] }", "clip 1 has no name"),
            ("{ clips: [{ name: \"a\", file: 3 }] }", "clip 1: file is a text in quotes"),
            ("{ clips: [{ name: \"a\", file: \"a\", way: \"up\" }] }", "clip 1 has the way up. It can be in_place or root"),
            (
                "{ clips: [{ name: \"a\", file: \"a\", part: [2, 2] }] }",
                "clip 1: part is where it begins and where it ends, in seconds",
            ),
            ("{ clips: [{ name: \"a\", file: \"a\" }, { name: \"a\", file: \"b\" }] }", "two clips are called a"),
            ("{ skeletons: [{ joints: \"x\", bones: { tail: \"a\" } }] }", "skeleton 1: nobody has a bone tail"),
        ] {
            assert_eq!(says(text), wanted);
        }
        assert!(ClipList::read("let clips = {\n  clips: [\n").unwrap_err().starts_with("line "));
    }
}
