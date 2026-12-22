//! How the pickers tell the app what was picked.
//!
//! A picker that changes something outside the UI (the render scale of the renderer, the skin of the [`Ui`])
//! does not do it itself: it keeps the request and emits an [`Action::Custom`] named for it, which comes out
//! of [`Ui::drain_actions`] with the widget's id. The host hands each one of those to [`route_picker_action`]
//! together with a [`PickerHost`], which carries out what was asked.

use super::render_scale::{RenderScalePicker, RenderScaleRequest};
use super::skin::{SkinPicker, SkinRequest};
use crate::{Action, Ui, WidgetId};

/// How far along the person is with what a picker offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerStage {
    /// They are trying it: apply it, and be ready for it to be taken back.
    Preview,
    /// They kept it.
    Commit,
    /// They put it back the way it was: apply what the request says again.
    Revert,
}

impl PickerStage {
    /// The end of the name of the [`Action::Custom`] a picker emits for this stage.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Commit => "commit",
            Self::Revert => "revert",
        }
    }
}

/// What the app does for the pickers. Every method has a default that does nothing, so a host
/// implements those it has something to say about.
pub trait PickerHost {
    /// The size of the output in pixels, which a render scale is planned against. `[0, 0]` for the size the
    /// picker was last told.
    fn output_size(&self) -> [u32; 2] {
        [0, 0]
    }

    /// Run the renderer at what the [`RenderScalePicker`] asks.
    fn apply_render_scale(&mut self, _request: &RenderScaleRequest) {}

    /// Dress the UI in the skin the [`SkinPicker`] asks for, with [`SkinRequest::apply`] or what the app does
    /// to load skins.
    fn apply_skin(&mut self, _ui: &mut Ui, _request: &SkinRequest) {}
}

/// Carries out the request behind `action` of the picker `id`, if it is one a picker made and the request
/// is still there. Says whether it did anything. Call it with every `(id, action)` of
/// [`Ui::drain_actions`].
pub fn route_picker_action(
    ui: &mut Ui,
    id: WidgetId,
    action: &Action,
    host: &mut dyn PickerHost,
) -> bool {
    let Action::Custom(tag) = action else {
        return false;
    };
    if RenderScalePicker::is_request_action(tag) {
        let size = host.output_size();
        let Some(picker) = ui.get_mut::<RenderScalePicker>(id) else {
            return false;
        };
        if size[0] > 0 && size[1] > 0 {
            picker.set_output_size(size);
        }
        let Some(request) = picker.take_request() else {
            return false;
        };
        host.apply_render_scale(&request);
        return true;
    }
    if SkinPicker::is_request_action(tag) {
        let Some(request) = ui
            .get_mut::<SkinPicker>(id)
            .and_then(SkinPicker::take_request)
        else {
            return false;
        };
        host.apply_skin(ui, &request);
        return true;
    }
    false
}
