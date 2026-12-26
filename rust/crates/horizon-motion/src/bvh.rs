//! `.bvh`, the text that most archives of motion capture are kept in: a skeleton, then a line of numbers for each frame.
//!
//! There is no norm for it. The names of the joints, the unit and the axis that points up are whatever the program that wrote
//! it likes, and [`carry_over`](crate::carry_over) finds them out from the figure.

use glam::{Quat, Vec3};
use horizon_mesh3d::rig::{Between, Clip, Joint, Keys, Rig, Track};

use crate::{MOST_JOINTS, Motion, Room, at_rest, placed, same_side, seconds_of};

#[derive(Clone, Copy, PartialEq)]
enum Channel {
    Move(usize),
    Turn(usize),
    /// Read and left out.
    Size,
}

struct Moved {
    joint: u32,
    channels: Vec<Channel>,
}

/// The words of a text with the numbers of their lines.
struct Words<'a> {
    lines: std::iter::Enumerate<std::str::Lines<'a>>,
    line: usize,
    words: std::str::SplitWhitespace<'a>,
}

impl<'a> Words<'a> {
    fn next(&mut self) -> Option<&'a str> {
        loop {
            if let Some(word) = self.words.next() {
                return Some(word);
            }
            let (line, text) = self.lines.next()?;
            (self.line, self.words) = (line + 1, text.split_whitespace());
        }
    }
    /// What is left of the line, which is a name that may have spaces.
    fn rest_of_line(&mut self) -> String {
        std::mem::replace(&mut self.words, "".split_whitespace()).collect::<Vec<_>>().join(" ")
    }
    fn wrong(&self, message: &str) -> String {
        format!("line {}: {message}", self.line)
    }
    fn number(&mut self, of: &str) -> Result<f32, String> {
        let word = self.next().ok_or_else(|| format!("it ends where {of} should be"))?;
        // Some programs write a comma.
        let value = word.parse::<f32>().or_else(|_| word.replacen(',', ".", 1).parse());
        let value = value.map_err(|_| self.wrong(&format!("{} is no number, and {of} should be one", short(word))))?;
        if value.is_finite() { Ok(value) } else { Err(self.wrong(&format!("{of} is not finite"))) }
    }
    fn expect(&mut self, wanted: &str) -> Result<(), String> {
        match self.next() {
            Some(word) if word.eq_ignore_ascii_case(wanted) => Ok(()),
            Some(word) => Err(self.wrong(&format!("{} stands where {wanted} should be", short(word)))),
            None => Err(format!("it ends where {wanted} should be")),
        }
    }
}

/// A word of the file as it stands in a message. It may be a megabyte long.
fn short(word: &str) -> String {
    let mut text: String = word.chars().filter(|c| !c.is_control()).take(24).collect();
    if word.chars().count() > 24 {
        text.push('…');
    }
    format!("\"{text}\"")
}

pub fn read(bytes: &[u8]) -> Result<Motion, String> {
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
    let mut words = Words { lines: text.lines().enumerate(), line: 1, words: "".split_whitespace() };
    if !words.next().is_some_and(|word| word.eq_ignore_ascii_case("HIERARCHY")) {
        return Err("it doesn't begin with HIERARCHY, so it is no .bvh".into());
    }
    let (joints, moved) = skeleton(&mut words)?;
    let stance = at_rest(&joints);
    let clip = frames(&mut words, &joints, &moved)?;
    let sized = moved.iter().any(|moved| moved.channels.contains(&Channel::Size));
    let warnings = if sized { vec!["It changes the size of joints, which is left out.".into()] } else { vec![] };
    Ok(Motion { rig: Rig { joints, bones: vec![], clips: vec![clip], beside: Default::default() }, stance, has_mesh: false, warnings })
}

/// The joints up to the word MOTION, which is read as well.
fn skeleton(words: &mut Words<'_>) -> Result<(Vec<Joint>, Vec<Moved>), String> {
    let (mut joints, mut moved): (Vec<Joint>, Vec<Moved>) = (vec![], vec![]);
    // The joints that are open, without the depth of the text on the stack of the program.
    let mut open: Vec<u32> = vec![];
    loop {
        let Some(word) = words.next() else { return Err("it ends within its skeleton".into()) };
        let parent = open.last().copied();
        match word.to_ascii_uppercase().as_str() {
            kind @ ("ROOT" | "JOINT" | "END") => {
                if (kind == "ROOT") != parent.is_none() {
                    return Err(words.wrong(&format!("{kind} is in the wrong place")));
                }
                if joints.len() == MOST_JOINTS {
                    return Err(words.wrong(&format!("there are more than {MOST_JOINTS} joints")));
                }
                let said = words.rest_of_line();
                let mut said = said.trim();
                // The bracket may stand on the same line.
                let opened = said.ends_with('{');
                said = said.trim_end_matches('{').trim();
                let name = match (kind, parent) {
                    ("END", Some(parent)) => format!("{} End", joints[parent as usize].name),
                    _ if said.is_empty() => format!("Joint {}", joints.len()),
                    _ => said.to_string(),
                };
                if !opened {
                    words.expect("{")?;
                }
                open.push(joints.len() as u32);
                joints.push(Joint { name, parent, rest: placed(Vec3::ZERO) });
            }
            "OFFSET" => {
                let Some(joint) = parent else { return Err(words.wrong("OFFSET stands outside of a joint")) };
                let mut at = Vec3::ZERO;
                for axis in 0..3 {
                    at[axis] = words.number("an offset")?;
                }
                joints[joint as usize].rest = placed(at);
            }
            "CHANNELS" => {
                let Some(joint) = parent else { return Err(words.wrong("CHANNELS stands outside of a joint")) };
                if moved.iter().any(|moved| moved.joint == joint) {
                    return Err(words.wrong("the joint has CHANNELS twice"));
                }
                let count = words.number("the number of channels")?;
                if !(0.0..=9.0).contains(&count) || count.fract() != 0.0 {
                    return Err(words.wrong("a joint has 0 to 9 channels"));
                }
                let mut channels = vec![];
                for _ in 0..count as usize {
                    let name = words.next().ok_or("it ends within its channels")?;
                    let lower = name.to_ascii_lowercase();
                    let axis = lower.bytes().next().and_then(|first| b"xyz".iter().position(|axis| *axis == first));
                    let channel = match (axis, lower.get(1..)) {
                        (Some(axis), Some("position")) => Channel::Move(axis),
                        (Some(axis), Some("rotation")) => Channel::Turn(axis),
                        (Some(_), Some("scale")) => Channel::Size,
                        _ => return Err(words.wrong(&format!("{} is no channel", short(name)))),
                    };
                    channels.push(channel);
                }
                moved.push(Moved { joint, channels });
            }
            "}" => {
                if open.pop().is_none() {
                    return Err(words.wrong("a bracket is closed that was never opened"));
                }
            }
            "MOTION" if open.is_empty() && !joints.is_empty() => return Ok((joints, moved)),
            "MOTION" => return Err(words.wrong("MOTION comes before the skeleton is finished")),
            _ => return Err(words.wrong(&format!("{} doesn't belong into a skeleton", short(word)))),
        }
    }
}

fn frames(words: &mut Words<'_>, joints: &[Joint], moved: &[Moved]) -> Result<Clip, String> {
    words.expect("Frames:")?;
    let count = words.number("the number of frames")?;
    words.expect("Frame")?;
    words.expect("Time:")?;
    let apart = words.number("the time of a frame")?;
    if !(1.0..=16_000_000.0).contains(&count) || count.fract() != 0.0 {
        return Err(words.wrong("the number of frames makes no sense"));
    }
    if !(1.0e-4..=10.0).contains(&apart) {
        return Err(words.wrong("the time of a frame makes no sense"));
    }
    let count = count as usize;
    let mut room = Room::new();
    let mut at: Vec<Vec<Vec3>> = vec![vec![]; moved.len()];
    let mut turned: Vec<Vec<Quat>> = vec![vec![]; moved.len()];
    for frame in 0..count {
        for (place, moved) in moved.iter().enumerate() {
            room.take(1)?;
            let mut to = joints[moved.joint as usize].rest.translation;
            let mut turn = Quat::IDENTITY;
            for channel in &moved.channels {
                let value = words.number("a value").map_err(|e| format!("frame {} of {count}: {e}", frame + 1))?;
                match channel {
                    Channel::Move(axis) => to[*axis] = value,
                    Channel::Turn(axis) => turn *= Quat::from_axis_angle(Vec3::AXES[*axis], value.to_radians()),
                    Channel::Size => (),
                }
            }
            at[place].push(to);
            turned[place].push(turn.normalize());
        }
    }
    let times = |keys: usize| (0..keys).map(|frame| (frame as f64 * f64::from(apart)) as f32).collect::<Vec<f32>>();
    let mut tracks = vec![];
    for (moved, (at, mut turned)) in moved.iter().zip(at.into_iter().zip(turned)) {
        let has = |wanted: fn(&Channel) -> bool| moved.channels.iter().any(wanted);
        let rest = joints[moved.joint as usize].rest.translation;
        if has(|channel| matches!(channel, Channel::Move(_))) && at.iter().any(|at| *at != rest) {
            let keys = Keys { between: Between::Linear, times: times(at.len()), values: at };
            tracks.push((moved.joint, Track::Translation(keys)));
        }
        if has(|channel| matches!(channel, Channel::Turn(_))) {
            same_side(&mut turned);
            let keys = Keys { between: Between::Linear, times: times(turned.len()), values: turned };
            tracks.push((moved.joint, Track::Rotation(keys)));
        }
    }
    if tracks.is_empty() {
        return Err("none of its joints moves".into());
    }
    Ok(Clip { name: String::new(), seconds: seconds_of(&tracks), tracks })
}
