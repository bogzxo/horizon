use horizon_camera::Camera2D;
use horizon_core::Rect;
use horizon_scene::World;

use crate::{Frame, components2d, graphics::Canvas};

/// An owned recording of the world pass. Playback can take place after the simulation has
/// moved on. The presentation side needs no entity references or scene resources.
#[derive(Clone, Debug)]
pub struct RenderWorld {
    pass_2d: Canvas,
    #[cfg(feature = "effects")]
    lighting: Option<(crate::lighting::Lighting2D, Rect)>,
}

impl RenderWorld {
    /// Extracts the captured components using the scene camera and fixed-step samples.
    /// Call at the end of the simulation frame, before handing the completed pass to the renderer.
    pub fn extract(
        world: &mut World,
        camera: Camera2D,
        viewport: Rect,
        alpha: f32,
        scale: f32,
    ) -> Self {
        let frame = Frame {
            viewport,
            scale_factor: scale,
            interpolation: alpha,
            ..Frame::default()
        };
        Self::extract_from(world, camera, &frame)
    }

    pub(super) fn extract_from(world: &mut World, camera: Camera2D, target: &Frame) -> Self {
        #[cfg(feature = "assets")]
        let prior_camera = world.resources.insert(super::DrawCamera(camera));

        let held = world.hold_drawn();

        #[cfg(feature = "assets")]
        if let Some(prior) = prior_camera {
            world.resources.insert(prior);
        } else {
            world.resources.remove::<super::DrawCamera>();
        }

        let mut frame = Frame {
            viewport: target.viewport,
            scale_factor: target.scale_factor,
            interpolation: target.interpolation,
            dt: target.dt,
            time: target.time,
            #[cfg(feature = "effects")]
            lighting: target.lighting.clone(),
            ..Frame::default()
        };
        frame.transformed(camera.transform(target.viewport), |frame| {
            components2d::draw_held(&held, &world.resources, frame, target.interpolation);
        });
        Self {
            pass_2d: frame.canvas,
            #[cfg(feature = "effects")]
            lighting: frame.lighting,
        }
    }

    pub fn pass_2d(&self) -> &Canvas {
        &self.pass_2d
    }

    pub fn draw_into(&self, frame: &mut Frame) {
        frame.canvas.append(&self.pass_2d);
        #[cfg(feature = "effects")]
        if self.lighting.is_some() {
            frame.lighting.clone_from(&self.lighting);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
const _: fn() = || {
    fn assert_shareable<T: Send + Sync>() {}
    assert_shareable::<RenderWorld>();
};
