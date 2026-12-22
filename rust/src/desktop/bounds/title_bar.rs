//! Opt-in hit testing for frameless windows.
use glam::Vec2;
use horizon_core::Rect;
use std::time::Duration;
use web_time::Instant;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::window::{CursorIcon, ResizeDirection};

/// How near an edge of a frameless window a press resizes it, in pixels at a scale of 100%
/// (C# `WindowManager.RESIZE_EDGE`).
pub const RESIZE_EDGE: f32 = 8.0;
/// How far along an edge from a corner the corner reaches, so a diagonal resize is not a needle to
/// thread (C# `WindowManager.RESIZE_CORNER`).
pub const RESIZE_CORNER: f32 = 18.0;

/// Which edges of the window a drag takes with it, for resizing a window that has no frame of
/// the system's (C# `WindowEdges`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WindowEdges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl WindowEdges {
    pub const NONE: Self = Self {
        left: false,
        right: false,
        top: false,
        bottom: false,
    };

    #[must_use]
    pub const fn is_none(self) -> bool {
        !(self.left || self.right || self.top || self.bottom)
    }

    /// The direction a compositor or the system resizes in, `None` for no edge or opposite edges.
    #[must_use]
    pub const fn direction(self) -> Option<ResizeDirection> {
        match (self.left, self.right, self.top, self.bottom) {
            (true, false, true, false) => Some(ResizeDirection::NorthWest),
            (false, true, true, false) => Some(ResizeDirection::NorthEast),
            (true, false, false, true) => Some(ResizeDirection::SouthWest),
            (false, true, false, true) => Some(ResizeDirection::SouthEast),
            (true, false, false, false) => Some(ResizeDirection::West),
            (false, true, false, false) => Some(ResizeDirection::East),
            (false, false, true, false) => Some(ResizeDirection::North),
            (false, false, false, true) => Some(ResizeDirection::South),
            _ => None,
        }
    }

    /// The pointer that says the edges resize the window, `None` for no edge.
    #[must_use]
    pub const fn cursor(self) -> Option<CursorIcon> {
        match self.direction() {
            Some(ResizeDirection::North | ResizeDirection::South) => Some(CursorIcon::NsResize),
            Some(ResizeDirection::East | ResizeDirection::West) => Some(CursorIcon::EwResize),
            Some(ResizeDirection::NorthWest | ResizeDirection::SouthEast) => {
                Some(CursorIcon::NwseResize)
            }
            Some(ResizeDirection::NorthEast | ResizeDirection::SouthWest) => {
                Some(CursorIcon::NeswResize)
            }
            None => None,
        }
    }
}

/// Which edges of a window of `size` a point is on, none when it is inside of them or off the
/// window (C# `WindowManager.EdgesAt`). A corner reaches further along each edge than an edge
/// reaches in, the way the system's own frames are, so the diagonal is easy to get hold of. The
/// point and the size are in the same pixels, `scale` is how many of them a pixel at 100% is.
#[must_use]
pub fn window_edges_at(at: Vec2, size: Vec2, scale: f32) -> WindowEdges {
    if !(scale.is_finite() && scale > 0.)
        || at.x < 0.
        || at.y < 0.
        || at.x > size.x
        || at.y > size.y
    {
        return WindowEdges::NONE;
    }
    let (edge, corner) = (RESIZE_EDGE * scale, RESIZE_CORNER * scale);
    let (left, right) = (at.x < edge, at.x >= size.x - edge);
    let (top, bottom) = (at.y < edge, at.y >= size.y - edge);
    if !(left || right || top || bottom) {
        return WindowEdges::NONE;
    }
    // On a side edge near the top or bottom is that corner, on the top or bottom edge near a side
    // is that corner.
    let (side, end) = (left || right, top || bottom);
    let mut edges = WindowEdges::NONE;
    if left || (end && at.x < corner) {
        edges.left = true;
    } else if right || (end && at.x >= size.x - corner) {
        edges.right = true;
    }
    if top || (side && at.y < corner) {
        edges.top = true;
    } else if bottom || (side && at.y >= size.y - corner) {
        edges.bottom = true;
    }
    edges
}

/// What the window is, for the borders of a frameless one. Physical client pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameMetrics {
    /// The client area's size.
    pub size: Vec2,
    /// The display's scale, which thickens the borders as the system's are.
    pub scale: f32,
    /// A maximized or fullscreen window has no borders to take hold of.
    pub filled: bool,
    pub resizable: bool,
}

/// Insert one per engine as a resource to delegate caption drag and double-click
/// to the window host. Supply physical client pixels and reserve every control
/// in holes. Do not also issue window.drag for those same presses. Update the
/// existing resource when the layout changes so unrelated repaints keep clicks.
#[derive(Default, Debug)]
pub struct TitleBarDragArea {
    bar: Rect,
    holes: Vec<Rect>,
    cursor: Option<Vec2>,
    previous: Option<(Instant, Vec2)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CaptionAction {
    Drag,
    ToggleMaximize,
    /// A press on a border of the frameless window.
    Resize(WindowEdges),
}

impl TitleBarDragArea {
    pub fn new(bar: Rect, holes: &[Rect]) -> Self {
        Self {
            bar,
            holes: holes.to_vec(),
            ..Self::default()
        }
    }

    pub fn set_geometry(&mut self, bar: Rect, holes: &[Rect]) {
        if self.bar != bar || self.holes != holes {
            self.bar = bar;
            self.holes.clear();
            self.holes.extend_from_slice(holes);
            self.previous = None;
        }
    }

    #[must_use]
    pub fn contains(&self, pixel: Vec2) -> bool {
        self.bar.contains(pixel) && !self.holes.iter().any(|hole| hole.contains(pixel))
    }

    /// Converts logical coordinates once. Winit cursor events already use pixels.
    #[must_use]
    pub fn contains_logical(&self, point: Vec2, scale: Vec2) -> bool {
        scale.is_finite() && scale.min_element() > 0. && self.contains(point * scale)
    }

    /// The borders under the pointer where it last was, none off the window or on a window that
    /// is filled or fixed in size.
    #[must_use]
    pub fn edges_under_pointer(&self, frame: FrameMetrics) -> WindowEdges {
        match self.cursor {
            Some(at) if frame.resizable && !frame.filled => {
                window_edges_at(at, frame.size, frame.scale)
            }
            _ => WindowEdges::NONE,
        }
    }

    // Unlike SDL hit tests, winit distinguishes motion from confirmed presses.
    #[cfg(test)]
    pub(crate) fn event(
        &mut self,
        event: &WindowEvent,
        now: impl FnOnce() -> Instant,
    ) -> Option<CaptionAction> {
        self.event_in_frame(event, None, now)
    }

    // A press on a border resizes before the bar is looked at, as in C# `WhatIsAt`.
    pub(crate) fn event_in_frame(
        &mut self,
        event: &WindowEvent,
        frame: Option<FrameMetrics>,
        now: impl FnOnce() -> Instant,
    ) -> Option<CaptionAction> {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Some(Vec2::new(position.x as f32, position.y as f32));
            }
            WindowEvent::CursorLeft { .. } => self.cursor = None,
            WindowEvent::Moved(_)
            | WindowEvent::Resized(_)
            | WindowEvent::Focused(false)
            | WindowEvent::Occluded(true)
            | WindowEvent::ScaleFactorChanged { .. } => {
                self.previous = None;
                self.cursor = None;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let previous = self.previous.take();
                if let Some(frame) = frame {
                    let edges = self.edges_under_pointer(frame);
                    if !edges.is_none() && edges.direction().is_some() {
                        return Some(CaptionAction::Resize(edges));
                    }
                }
                let point = self.cursor.filter(|p| self.contains(*p))?;
                let time = now();
                if let Some((last, at)) = previous
                    && time
                        .checked_duration_since(last)
                        .is_some_and(|dt| dt < Duration::from_millis(450))
                    && (point - at).abs().max_element() <= 4.
                {
                    return Some(CaptionAction::ToggleMaximize);
                }
                self.previous = Some((time, point));
                return Some(CaptionAction::Drag);
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CaptionAction::{Drag, ToggleMaximize};
    use winit::{dpi::PhysicalPosition, event::DeviceId};

    fn bar() -> TitleBarDragArea {
        TitleBarDragArea::new(
            Rect::new(0., 0., 800., 34.),
            &[Rect::new(40., 0., 160., 34.)],
        )
    }

    fn motion(area: &mut TitleBarDragArea, x: f64, y: f64) {
        let event = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        };
        assert_eq!(
            area.event(&event, || panic!("motion cannot be a click")),
            None
        );
    }
    fn press(area: &mut TitleBarDragArea, time: Instant) -> Option<CaptionAction> {
        area.event(
            &WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state: ElementState::Pressed,
                button: MouseButton::Left,
            },
            || time,
        )
    }

    #[test]
    fn motion_and_reentry_never_count_as_presses() {
        let mut area = bar();
        for _ in 0..100 {
            motion(&mut area, 400., 12.);
        }
        motion(&mut area, 512., 8.);
        area.event(
            &WindowEvent::CursorLeft {
                device_id: DeviceId::dummy(),
            },
            Instant::now,
        );
        motion(&mut area, 512., 8.);
        let now = Instant::now();
        assert_eq!(press(&mut area, now), Some(Drag));
        motion(&mut area, 514., 8.);
        assert!(area.previous.is_some());
        motion(&mut area, 100., 8.);
        assert_eq!(press(&mut area, now + Duration::from_millis(150)), None);
        motion(&mut area, 512., 8.);
        assert_eq!(
            press(&mut area, now + Duration::from_millis(200)),
            Some(Drag)
        );
    }

    #[test]
    fn only_a_confirmed_pair_toggles_once() {
        let mut area = bar();
        let now = Instant::now();
        motion(&mut area, 350., 15.);
        assert_eq!(press(&mut area, now), Some(Drag));
        motion(&mut area, 352., 16.);
        motion(&mut area, 353., 17.);
        area.set_geometry(area.bar, &[Rect::new(40., 0., 160., 34.)]);
        assert_eq!(
            press(&mut area, now + Duration::from_millis(220)),
            Some(ToggleMaximize)
        );
        assert_eq!(
            press(&mut area, now + Duration::from_millis(340)),
            Some(Drag)
        );
    }

    #[test]
    fn timeout_and_slop_boundaries() {
        let now = Instant::now();
        for (millis, dx, dy, action) in [
            (449, 4., 4., ToggleMaximize),
            (450, 0., 0., Drag),
            (150, 5., 0., Drag),
            (150, 0., -5., Drag),
        ] {
            let mut area = bar();
            motion(&mut area, 200., 10.);
            assert_eq!(press(&mut area, now), Some(Drag));
            motion(&mut area, 200. + dx, 10. + dy);
            assert_eq!(
                press(&mut area, now + Duration::from_millis(millis)),
                Some(action)
            );
        }
    }

    #[test]
    fn window_changes_reset_click_history() {
        let now = Instant::now();
        for event in [
            WindowEvent::Moved(PhysicalPosition::new(5, 20)),
            WindowEvent::Resized(winit::dpi::PhysicalSize::new(800, 600)),
            WindowEvent::Focused(false),
            WindowEvent::Occluded(true),
        ] {
            let mut area = bar();
            motion(&mut area, 300., 16.);
            assert_eq!(press(&mut area, now), Some(Drag));
            area.event(&event, Instant::now);
            motion(&mut area, 300., 16.);
            assert_eq!(
                press(&mut area, now + Duration::from_millis(200)),
                Some(Drag)
            );
        }
    }
}
