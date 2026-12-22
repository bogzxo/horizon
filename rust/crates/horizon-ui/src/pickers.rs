//! Reusable picker widgets ported from `Horizon.UI.Components`:
//! [`ColorPicker`], [`ColorPickerDialog`], [`ArtPicker`], [`Selector`],
//! [`SkinPicker`], and [`RenderScalePicker`].

mod art;
mod host;
mod render_scale;
pub(crate) mod selector;
mod skin;

pub use crate::dialogs::{
    ColorPicker, ColorPickerDialog, classify_gamut, color_from_hex, color_to_hex, hsv_to_rgb,
    rgb_to_hsv,
};
pub use art::{ArtEntry, ArtPicker};
pub use host::{PickerHost, PickerStage, route_picker_action};
pub use render_scale::{
    RenderComposition, RenderScalePicker, RenderScalePlan, RenderScalePolicy, RenderScaleRequest,
    RenderScaleSettings, Upscaler,
};
pub use selector::Selector;
pub use skin::{SkinOption, SkinPicker, SkinRequest};
