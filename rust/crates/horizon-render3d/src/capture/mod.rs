//! What can be seen from a point, in the six faces of a cube (plan sections 7.3 and 7.4). Each face goes through the same
//! passes as a view of the world. This is what those passes have to know of it.

use crate::frame::FrameContext;

/// How many texels of a sun's shadow go into a pixel of a face, along each side.
pub const FINER_SHADOWS: f32 = 8.0;

/// Views that a folder keeps something for: those of the world, and behind them the faces, if there are any.
pub fn view_slots(ctx: &FrameContext<'_>) -> usize {
    (ctx.world.views.len() + usize::from(!ctx.world.light_probes.is_empty())).max(ctx.view_index + 1)
}

/// The shader that draws the backs of surfaces too. Something that stands inside a wall has to see that it does.
pub fn both_sides(source: &str) -> String {
    const ONE: &str = "const BOTH_SIDES = false;";
    debug_assert_eq!(source.matches(ONE).count(), 1);
    source.replace(ONE, "const BOTH_SIDES = true;")
}
