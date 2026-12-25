//! What scripts draw to see what they do, with `debug`. It is no part of the game: a snapshot has none of it, and a
//! preview shows nothing. It stays for as many ticks as its script says, so a game that is stopped keeps it.
use hidl_runtime::{Fields, Heap, Trap, Value};
use horizon_scene::World;

use super::{
    super::{
        convert::{as_f64, color_of},
        plane2d::seconds,
    },
    GameplayHost, read_vec2,
};
use crate::{
    components2d::{DebugDraw2D, DebugStyle},
    core::Color,
};

/// More than this in one tick is a loop that got out of hand, and would only slow the picture down.
const MOST: usize = 10_000;

const USUAL: Color = Color::WHITE;

impl GameplayHost {
    /// The tick that begins takes away what was to be seen up to here.
    pub(super) fn age_drawings(&mut self, world: &mut World) {
        if self.has_drawn
            && let Some(drawings) = world.resources.get::<DebugDraw2D>()
        {
            self.has_drawn = drawings.end_tick();
        }
    }

    /// The world goes to another tick, whose scripts have drawn something else.
    pub(super) fn forget_drawings(&mut self, world: &World) {
        if std::mem::take(&mut self.has_drawn)
            && let Some(drawings) = world.resources.get::<DebugDraw2D>()
        {
            drawings.forget_ticks();
        }
    }

    /// Takes away all that is to be seen for as long as a preview runs, see [`put_drawings`](Self::put_drawings).
    pub(in crate::gameplay) fn take_drawings(&mut self, world: &mut World) -> (Option<DebugDraw2D>, bool) {
        (world.resources.remove(), std::mem::take(&mut self.has_drawn))
    }

    /// Puts it back in the place of what the preview has drawn.
    pub(in crate::gameplay) fn put_drawings(&mut self, world: &mut World, (drawings, has_drawn): (Option<DebugDraw2D>, bool)) {
        world.resources.remove::<DebugDraw2D>();
        if let Some(drawings) = drawings {
            world.resources.insert(drawings);
        }
        self.has_drawn = has_drawn;
    }

    /// Whether what scripts draw is to be seen, here and in the scenes that follow. They go on drawing without it.
    pub fn show_drawings(&mut self, world: Option<&World>, shown: bool) {
        self.hides_drawings = !shown;
        if let Some(drawings) = world.and_then(|world| world.resources.get::<DebugDraw2D>()) {
            drawings.set_shown(shown);
        }
    }

    /// Hands what the scripts of a tick have drawn to the world, which paints it over its picture.
    pub(super) fn hand_drawings(&mut self, world: &mut World) -> Result<(), Trap> {
        let wanted = self.globals.asked.drawings;
        let mut next = self.vm.global(wanted)?.clone();
        if matches!(next, Value::Null) {
            return Ok(());
        }
        self.vm.set_global(wanted, Value::Null)?;
        if self.is_3d {
            return Ok(());
        }
        let heap = self.vm.heap();
        let mut asked = Vec::new();
        while let Value::Object(one) = next
            && asked.len() < MOST
        {
            let fields = heap.object(one)?;
            asked.push(one);
            next = fields.get("before").cloned().unwrap_or(Value::Null);
        }
        let drawings = world.resources.get_or_default::<DebugDraw2D>();
        drawings.set_shown(!self.hides_drawings);
        for one in asked.into_iter().rev() {
            let fields = heap.object(one)?;
            draw(heap, fields, drawings, self.tick_length);
        }
        self.has_drawn = true;
        Ok(())
    }
}

/// One with a place or a size that is none is left out, as it may well be what the script is looking for.
fn draw(heap: &Heap, fields: &Fields, drawings: &DebugDraw2D, dt: f32) -> Option<()> {
    let point = |name: &str| read_vec2(heap, fields.get(name)?).filter(|point| point.is_finite());
    let number = |name: &str| fields.get(name).and_then(as_f64).map(|n| n as f32).filter(|n| n.is_finite());
    let color = match fields.get("color") {
        Some(Value::Int(hex)) => color_of(*hex),
        Some(Value::Vec3([r, g, b])) => Color::rgb(*r, *g, *b),
        Some(Value::Vec4(color)) => Color::rgba(color[0], color[1], color[2], color[3]),
        _ => USUAL,
    };
    let time = fields.get("time").and_then(seconds).unwrap_or(0.0);
    let ticks = if dt > 0.0 { (time / dt).round_ties_even().clamp(1.0, 1e6) as u32 } else { 1 };
    let style = DebugStyle::new(color);
    let Some(Value::Text(what)) = fields.get("what") else { return None };
    let at = point("at")?;
    match what.as_str() {
        "line" => {
            let to = point("to")?;
            drawings.for_ticks(ticks, |drawings| drawings.line(at, to, style));
        }
        "arrow" => {
            let to = point("to")?;
            drawings.for_ticks(ticks, |drawings| drawings.arrow(at, to, style));
        }
        "box" => {
            let size = point("to")?;
            drawings.for_ticks(ticks, |drawings| drawings.rect(at, size, 0.0, style));
        }
        "circle" => {
            let radius = number("to")?;
            drawings.for_ticks(ticks, |drawings| drawings.circle(at, radius, style));
        }
        "text" => {
            let Some(Value::Text(text)) = fields.get("to") else { return None };
            drawings.for_ticks(ticks, |drawings| drawings.text(at, text.as_str(), style));
        }
        _ => return None,
    }
    Some(())
}
