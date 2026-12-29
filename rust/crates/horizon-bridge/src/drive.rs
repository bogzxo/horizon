//! What somebody asks of a game that they play from outside: ticks that go by only when they are wanted, inputs that come at their
//! tick, values, frames and measurements.
//!
//! A [`Drive`] is the content of [`BridgeMessage::Drive`](crate::BridgeMessage::Drive), and each has one answer, in the order in
//! which they came. The game waits in between, however long the other side thinks. Everything that is pressed here goes into the
//! input of the game. The mouse and the keyboard of the computer aren't touched and nobody else's window sees any of it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// More ticks than this aren't run at once. That are ten minutes at 60 a second.
pub const MOST_TICKS: u32 = 36_000;
/// More frames than this aren't drawn for one question.
pub const MOST_FRAMES: u32 = 600;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Drive {
    /// Lets ticks go by, with what is pressed in them. The game stands still before and afterwards. Zero ticks only read and draw.
    Run(Run),
    /// Lets the game go on by itself, as fast as its clock goes.
    GoOn,
    /// Holds it, and answers when no tick runs any more.
    Hold,
    /// Runs a line of HIDL in the scene, which may change it. Its last value comes as text.
    Evaluate { code: String },
    /// Draws the same moment again and again and says how long that takes.
    Measure(Measure),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub ticks: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Press>,
    /// Expressions such as `scene.Player.position.y`, which change nothing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<String>,
    /// Ticks between two rows of what is read. Without it there is one row, at the end.
    pub every: Option<u32>,
    /// Ticks after which there is a row and a frame too, beside those at the end.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub looks: Vec<u32>,
    /// The game stops as soon as this expression is true.
    pub until: Option<String>,
    /// Frames of what happens.
    pub film: Option<Film>,
}

/// Something that is pressed or said, `at` so many ticks after the first one of the [`Run`]. One of the last fields says what.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Press {
    pub at: u32,
    /// Ticks for which it is held. One without it.
    #[serde(rename = "for", skip_serializing_if = "Option::is_none")]
    pub lasts: Option<u32>,
    /// An action of the project, or one of the engine such as `move_x`, whatever key it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// How far an action is pushed, from -1 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f32>,
    /// A key as in a `project.hor`, such as `Space` or `Pad.A`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Pixels of the frame that was drawn last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click: Option<[f32; 2]>,
    /// `left` without it, or `right` or `middle`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button: Option<String>,
    /// An entity by its name, or a part of a layout by its name or by what it shows. `remove#2` is the second one of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_on: Option<String>,
    /// Pixels of the frame that was drawn last. With `click` the pointer drags to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_to: Option<[f32; 2]>,
    /// How far the mouse itself moves, in pixels, for a game that holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<[f32; 2]>,
    /// Lines, up is positive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll: Option<f32>,
}

/// Frames are written as `frame_00000.png` and so on into `folder`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Film {
    pub folder: String,
    /// Pixels.
    pub size: [u32; 2],
    /// The interface has the room of a window of this size. Otherwise it is as large in the frame as in a window of 1920 by 1080.
    #[serde(default)]
    pub as_window: bool,
    /// Ticks from one frame to the next. The first one is drawn before the first tick, and without this field only one is, at the
    /// end.
    #[serde(default)]
    pub every: Option<u32>,
    #[serde(default)]
    pub look: Option<Look>,
    /// One of the debug views of the renderer, such as `normals`.
    #[serde(default)]
    pub view: Option<String>,
    /// A frame doesn't wait for the bounced light. The answer says in `missing` how much of it is there.
    #[serde(default)]
    pub quick: bool,
}

/// From where a frame is drawn. What isn't given is as the camera of the game has it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// The place of the camera. In 2D the middle of the frame.
    pub from: Option<Vec<f32>>,
    /// In 3D the place it looks at.
    pub at: Option<[f32; 3]>,
    /// Degrees from the lower to the upper edge.
    pub fov: Option<f32>,
    /// In 3D the metres from the lower to the upper edge, for a frame without perspective, such as a map from above.
    pub height: Option<f32>,
    /// In 2D, how much larger everything is.
    pub zoom: Option<f32>,
    /// An entity that has a camera, or one that is to fill the frame.
    pub entity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub frames: u32,
    /// Pixels.
    pub size: [u32; 2],
    #[serde(default)]
    pub look: Option<Look>,
}

/// How a [`Drive`] went. The state of the game stands in `state`, whatever was asked.
#[derive(Debug, Clone, PartialEq)]
pub struct Driven {
    pub request_id: i64,
    pub result: Result<Value, String>,
}

impl Run {
    /// What is wrong with it before anything runs.
    pub fn refuses(&self) -> Option<String> {
        if self.ticks > MOST_TICKS {
            return Some(format!("{} ticks exceed the maximum of {MOST_TICKS} per call", self.ticks));
        }
        if self.every == Some(0) || self.film.as_ref().is_some_and(|film| film.every == Some(0)) {
            return Some("every must be at least 1 tick".into());
        }
        if let Some(film) = &self.film
            && let Some(every) = film.every
            && self.ticks / every >= MOST_FRAMES
        {
            return Some(format!("{} frames exceed the maximum of {MOST_FRAMES}", self.ticks / every + 1));
        }
        if self.looks.len() as u32 >= MOST_FRAMES {
            return Some(format!("{} samples exceed the maximum of {MOST_FRAMES}", self.looks.len()));
        }
        if self.ticks == 0 && !self.events.is_empty() {
            return Some("input requires at least 1 tick".into());
        }
        self.events.iter().find_map(|event| {
            let all = [
                event.action.is_some(),
                event.key.is_some(),
                event.text.is_some(),
                event.click.is_some() || event.move_to.is_some(),
                event.click_on.is_some(),
                event.look.is_some(),
                event.scroll.is_some(),
            ];
            match all.into_iter().filter(|given| *given).count() {
                1 if event.at >= self.ticks => Some(format!("an input is set for tick {}, but only {} ticks run", event.at, self.ticks)),
                1 => None,
                0 => Some("an input requires an action, key, text, click, click_on, move_to, look or scroll".into()),
                _ => Some("an input can have only one of action, key, text, click, click_on, look and scroll. Use two inputs instead".into()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BridgeMessage;
    use serde_json::json;

    #[test]
    fn what_is_asked_comes_through_the_bridge_as_it_was() {
        let run = json!({"type": "drive", "requestId": 7, "what": {"do": "run", "ticks": 90, "read": ["scene.Player.position"], "every": 30,
            "events": [{"at": 0, "for": 60, "action": "move_x", "value": 1.0}, {"at": 70, "click": [10.0, 20.0]}],
            "film": {"folder": "f", "size": [960, 540], "every": 10}}});
        let message = BridgeMessage::from_json(&run).unwrap();
        let BridgeMessage::Drive { request_id: 7, what: Drive::Run(asked) } = &message else { panic!("{message:?}") };
        assert_eq!((asked.ticks, asked.events[0].lasts, asked.events[1].click), (90, Some(60), Some([10.0, 20.0])));
        assert_eq!(asked.refuses(), None);
        assert_eq!(BridgeMessage::from_json(&message.to_json()).unwrap(), message);
        for what in [Drive::GoOn, Drive::Hold, Drive::Evaluate { code: "1 + 1".into() }] {
            let message = BridgeMessage::Drive { request_id: 1, what };
            assert_eq!(BridgeMessage::from_json(&message.to_json()).unwrap(), message);
        }
        for result in [Ok(json!({"tick": 3})), Err("no".to_owned())] {
            let message = BridgeMessage::Driven(Driven { request_id: 2, result });
            assert_eq!(BridgeMessage::from_json(&message.to_json()).unwrap(), message);
        }
    }

    #[test]
    fn a_run_that_makes_no_sense_is_refused_before_it_begins() {
        let press = |press: Press| Run { ticks: 10, events: vec![press], ..Run::default() }.refuses();
        assert!(press(Press::default()).unwrap().contains("requires an action"));
        let two = Press { key: Some("Space".into()), text: Some("a".into()), ..Press::default() };
        assert!(press(two).unwrap().contains("Use two inputs"));
        let late = Press { at: 10, key: Some("Space".into()), ..Press::default() };
        assert!(press(late).unwrap().contains("only 10 ticks"));
        assert!(Run { ticks: MOST_TICKS + 1, ..Run::default() }.refuses().is_some());
        let film = Film { folder: String::new(), size: [64, 64], every: Some(1), ..Film::default() };
        assert!(Run { ticks: MOST_FRAMES, film: Some(film), ..Run::default() }.refuses().unwrap().contains("601 frames"));
    }
}
