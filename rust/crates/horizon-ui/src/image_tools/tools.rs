//! The buttons for a toolbar over an image.

use glam::Vec2;

use super::{Overlay, PairMode};
use crate::Action;
use crate::controls::Tool;
use crate::image_view::{STEP, Zoom};
use crate::look::Icon;

/// What a button of the toolbar over an image does. [`ImageInspector::tools`](super::ImageInspector::tools) and
/// [`ImagePairView::tools`](super::ImagePairView::tools) give those that there are, for a [`Toolbar`](crate::controls::Toolbar)
/// that the program puts where it likes, and their `press` does what one of them says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageTool {
    /// All of it is seen.
    Fit,
    /// A pixel of the image is one of the screen.
    RealSize,
    ZoomOut,
    ZoomIn,
    /// A quarter clockwise.
    Turn,
    /// Squares behind what one can see through.
    Checks,
    /// Lines between the pixels, from close by.
    Grid,
    Darker,
    /// The exposure is 0 again. The button says what it is.
    Exposure,
    Brighter,
    /// On to the next tone map. The button says which one it is.
    ToneMap,
    Overlay(Overlay),
    /// How two versions are looked at.
    Mode(PairMode),
}

impl ImageTool {
    pub(super) const ZOOM: [Self; 4] = [Self::Fit, Self::RealSize, Self::ZoomOut, Self::ZoomIn];
    pub(super) const LIGHT: [Self; 7] = [
        Self::Darker,
        Self::Exposure,
        Self::Brighter,
        Self::ToneMap,
        Self::Overlay(Overlay::FalseColor),
        Self::Overlay(Overlay::Zebras),
        Self::Overlay(Overlay::Split),
    ];
    pub(super) const MODES: [Self; 3] =
        [Self::Mode(PairMode::SideBySide), Self::Mode(PairMode::Swipe), Self::Mode(PairMode::Difference)];

    /// The one that was pressed, from what the toolbar says.
    #[must_use]
    pub fn of(action: &Action) -> Option<Self> {
        let Action::Custom(id) = action else {
            return None;
        };
        let all = [&Self::MODES[..], &Self::ZOOM, &[Self::Turn, Self::Checks, Self::Grid], &Self::LIGHT];
        all.into_iter().flatten().copied().find(|tool| tool.id() == id)
    }

    /// Whether it changes the light, which only an HDR image has.
    #[must_use]
    pub const fn is_for_light(self) -> bool {
        matches!(self, Self::Darker | Self::Exposure | Self::Brighter | Self::ToneMap | Self::Overlay(_))
    }

    const fn id(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::RealSize => "1:1",
            Self::ZoomOut => "-",
            Self::ZoomIn => "+",
            Self::Turn => "Rotate",
            Self::Checks => "α",
            Self::Grid => "Grid",
            Self::Darker => "EV-",
            Self::Exposure => "Exposure",
            Self::Brighter => "EV+",
            Self::ToneMap => "Tone Mapping",
            Self::Overlay(overlay) => overlay.name(),
            Self::Mode(PairMode::SideBySide) => "Side by Side",
            Self::Mode(PairMode::Swipe) => "Swipe",
            Self::Mode(PairMode::Difference) => "Difference",
        }
    }

    fn icon(self) -> Option<Icon> {
        match self {
            Self::Turn => Icon::named("redo"),
            Self::Checks => Some(Icon::EYE),
            Self::Grid => Icon::named("table"),
            _ => None,
        }
    }

    const fn tip(self) -> &'static str {
        match self {
            Self::Fit => "Fit to window (0)",
            Self::RealSize => "Actual size (1)",
            Self::ZoomOut => "Zoom Out (-)",
            Self::ZoomIn => "Zoom In (+)",
            Self::Turn => "Rotate 90° clockwise (R)",
            Self::Checks => "Checkerboard behind transparent areas (B)",
            Self::Grid => "Pixel grid at high zoom (G)",
            Self::Darker => "Decrease exposure by 0.25 EV, with Shift by 1 EV ([)",
            Self::Exposure => "Exposure in EV. Click to reset to 0 (\\)",
            Self::Brighter => "Increase exposure by 0.25 EV, with Shift by 1 EV (])",
            Self::ToneMap => "Next tone mapping operator: Reinhard, ACES, AgX, Linear (T)",
            Self::Overlay(Overlay::FalseColor) => "False color by luminance (F)",
            Self::Overlay(Overlay::Zebras) => "Zebra pattern on areas outside the SDR range (Z)",
            Self::Overlay(Overlay::Split) => "Split view with SDR on the left. Drag the divider (S)",
            Self::Mode(PairMode::SideBySide) => "Side by side (S)",
            Self::Mode(PairMode::Swipe) => "Swipe between old and new version (W)",
            Self::Mode(PairMode::Difference) => "Highlight differing pixels (D)",
        }
    }

    const fn begins_group(self) -> bool {
        matches!(self, Self::Fit | Self::Turn | Self::Checks | Self::Darker | Self::Overlay(Overlay::FalseColor))
    }

    /// The button. It says its name, unless there is something to say that changes.
    pub(super) fn button(self, is_chosen: bool) -> Tool {
        let button = Tool::new(self.id(), self.id()).with_icon(self.icon()).with_tip(self.tip());
        Tool { is_chosen, begins_group: self.begins_group(), ..button }
    }

    /// Changes the zoom if that is what it does.
    pub(super) fn change_zoom(self, zoom: &mut Zoom, content: Vec2, room: Vec2) {
        match self {
            Self::Fit => zoom.fit(),
            Self::RealSize => zoom.real_size(),
            Self::ZoomOut => zoom.zoom_by(1.0 / STEP, Vec2::ZERO, content, room),
            Self::ZoomIn => zoom.zoom_by(STEP, Vec2::ZERO, content, room),
            _ => {}
        }
    }
}
