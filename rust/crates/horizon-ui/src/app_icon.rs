//! The icon of a program, which has a drawing for each size. The one that fits is shown, on whole pixels, so that its lines are
//! sharp in a title bar as well as on a large card.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Filter, Font, Image, icon_frame};
use horizon_input::{Event, InputEvent, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// An icon file of Windows, whose drawings are PNG files. A copy of it shares what was read.
#[derive(Clone, Debug)]
pub struct AppIcon {
    file: Cow<'static, [u8]>,
    /// The drawings that were needed, by where each begins in the file.
    drawings: Arc<Mutex<BTreeMap<usize, Option<Image>>>>,
}

impl AppIcon {
    #[must_use]
    pub fn new(file: impl Into<Cow<'static, [u8]>>) -> Self {
        Self { file: file.into(), drawings: Arc::default() }
    }

    /// The drawing for a width in pixels, the next larger one if there is none. `None` when the file can't be read.
    #[must_use]
    pub fn drawing(&self, pixels: u32) -> Option<Image> {
        let png = icon_frame(&self.file, pixels)?;
        let start = png.as_ptr().addr() - self.file.as_ptr().addr();
        let mut drawings = self.drawings.lock().unwrap_or_else(PoisonError::into_inner);
        drawings.entry(start).or_insert_with(|| Image::decode(png, Filter::Linear).ok()).clone()
    }

    /// Paints it into the middle of `area`, as large as there is room for.
    pub fn paint(&self, canvas: &mut Canvas, area: Rect, opacity: f32) {
        let scale = canvas.pixel_scale();
        let pixels = (area.width.min(area.height) * scale).round();
        if pixels < 1.0 {
            return;
        }
        let side = Vec2::splat(pixels / scale);
        let corner = ((area.center() - side * 0.5) * scale).round() / scale;
        if let Some(drawing) = self.drawing(pixels as u32) {
            canvas.image(&drawing, Rect::from_min_size(corner, side), Color::WHITE.with_alpha(opacity));
        }
    }
}

/// Shows the icon of a program.
#[derive(Clone, Debug)]
pub struct AppIconView {
    icon: AppIcon,
    name: String,
    opens: bool,
}

impl AppIconView {
    /// `name` is that of the program.
    #[must_use]
    pub fn new(icon: AppIcon, name: impl Into<String>) -> Self {
        Self { icon, name: name.into(), opens: false }
    }

    /// One that opens something, and says [`Action::Pressed`] as soon as it's pressed. The keyboard stays where it is.
    #[must_use]
    pub const fn that_opens(mut self) -> Self {
        self.opens = true;
        self
    }
}

impl Widget for AppIconView {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let role = if self.opens { Role::Button } else { Role::Image };
        Some(AccessNode::new(role, self.name.clone(), bounds))
    }

    fn hit_test_visible(&self) -> bool {
        self.opens
    }

    fn leaves_focus(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.opens.then_some(Cursor::Pointer)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.icon.paint(ctx.canvas, ctx.bounds, 1.0);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if self.opens
            && let InputEvent::Pointer(pointer) = &event.event
            && pointer.phase == Phase::Down
            && pointer.button == MouseButton::Left
            && ctx.bounds.contains(pointer.position)
        {
            ctx.emit(Action::Pressed);
            ctx.consume();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_drawings_shows_nothing() {
        for file in [&b""[..], b"no icon"] {
            assert!(AppIcon::new(file).drawing(16).is_none());
        }
    }

    #[test]
    fn only_one_that_opens_something_is_a_button() {
        let bounds = Rect::new(0.0, 0.0, 16.0, 16.0);
        let shown = AppIconView::new(AppIcon::new(&b""[..]), "Studio");
        let role = |view: &AppIconView| view.access_node(bounds).map(|node| (node.role, node.name));
        assert_eq!((role(&shown), shown.hit_test_visible()), (Some((Role::Image, "Studio".to_owned())), false));
        let opens = shown.that_opens();
        assert_eq!((role(&opens), opens.hit_test_visible()), (Some((Role::Button, "Studio".to_owned())), true));
    }
}
