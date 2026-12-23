//! The room the system's own frame controls take of a window whose content runs under its title
//! bar (C# `PlatformFrameInsets`, `IPlatformWindow.NativeChrome`). On macOS the program asks for
//! the title bar to be transparent and the content to fill the window
//! ([`super::DesktopConfig::native_chrome`]); the traffic lights stay and the UI's own title bar
//! leaves room for them. Nowhere else has such controls to leave room for.
//!
//! C# reads the buttons' frames from AppKit; `winit` 0.30 has no such query, so the numbers here
//! are AppKit's placement of the three buttons in the compact bar the window gets, in points.

/// What the frame controls cover of the window's top edge, in logical points. Multiply by the
/// display scale ([`Self::scaled`]) for the window's pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameInsets {
    /// From the left edge to the right of the last button.
    pub leading: f32,
    /// How tall the title bar the buttons sit in is.
    pub height: f32,
    /// The room kept clear on the right, mirroring the buttons' margin on the left.
    pub trailing: f32,
    /// Whether the UI's bar is to be exactly `height` tall.
    pub exact: bool,
}

impl FrameInsets {
    pub const NONE: Self = Self {
        leading: 0.0,
        height: 0.0,
        trailing: 0.0,
        exact: false,
    };

    /// AppKit's close, minimise and zoom buttons in the compact bar of a window with a toolbar. Measured on macOS 27,
    /// the last one ends at 72 and their middle is 20 from the top.
    pub const MACOS_TRAFFIC_LIGHTS: Self = Self {
        leading: 72.0,
        height: 40.0,
        trailing: 12.0,
        exact: false,
    };

    #[must_use]
    pub fn is_none(self) -> bool {
        self.height <= 0.0 && self.leading <= 0.0 && self.trailing <= 0.0
    }

    /// The same in the window's pixels at a display scale.
    #[must_use]
    pub fn scaled(self, scale: f32) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        Self {
            leading: self.leading * scale,
            height: self.height * scale,
            trailing: self.trailing * scale,
            exact: self.exact,
        }
    }
}
