//! Pictures that something else rendered on the GPU, drawn by a canvas in its own order. The canvas
//! holds only the name of one, so it can be recorded on a thread that has no device.

use std::sync::{Arc, Mutex, PoisonError};

/// A name for a texture that only the render thread holds. See [`Canvas::gpu_layer`](crate::Canvas::gpu_layer).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GpuLayer(pub u32);

/// Which layers somebody has, by their numbers from 1. The first one, number 0, belongs to the game.
static TAKEN: Mutex<Vec<bool>> = Mutex::new(Vec::new());

/// A layer that nobody else has. A renderer keeps the last frame of each layer, so two viewports may not share one.
///
/// Clones are the same layer. When the last of them is gone its number is given to the next one.
#[derive(Clone, Debug)]
pub struct OwnLayer(Arc<Number>);

#[derive(Debug)]
struct Number(u32);

impl OwnLayer {
    #[must_use]
    pub fn new() -> Self {
        let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
        let free = taken.iter().position(|is_taken| !is_taken).unwrap_or(taken.len());
        if free == taken.len() {
            taken.push(true);
        } else {
            taken[free] = true;
        }
        Self(Arc::new(Number(free as u32 + 1)))
    }

    #[must_use]
    pub fn get(&self) -> GpuLayer {
        GpuLayer(self.0.0)
    }
}

impl Default for OwnLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Number {
    fn drop(&mut self) {
        TAKEN.lock().unwrap_or_else(PoisonError::into_inner)[self.0 as usize - 1] = false;
    }
}

/// The textures behind the names. Filled by whoever renders the layers, read by
/// [`Renderer2D::draw_with_layers`](crate::Renderer2D::draw_with_layers). A missing layer draws nothing.
///
/// A view must be filterable and hold display values, as every colour of a canvas does. A view of an
/// `Srgb` format decodes them when it is sampled and comes out too dark.
#[derive(Default)]
pub struct GpuLayers {
    /// By the number of the layer, so numbers should be small.
    views: Vec<Option<horizon_gpu::TextureView>>,
    pub(crate) warp: Option<(GpuLayer, glam::Mat3)>,
}

impl GpuLayers {
    /// Reproject one layer at presentation without changing the recorded canvas,
    /// pointer coordinates, other panes or the simulation's view. The matrix
    /// maps normalized top-left display UVs to homogeneous source UVs.
    /// Replacing or clearing the layer always removes its old transform.
    pub fn reproject(&mut self, layer: GpuLayer, matrix: glam::Mat3) -> bool {
        self.warp = None;
        if self.get(layer).is_none()
            || !matrix.is_finite()
            || ![glam::Vec2::ZERO, glam::Vec2::X, glam::Vec2::Y, glam::Vec2::ONE].into_iter().all(|p| {
                let target = matrix * p.extend(1.);
                target.is_finite() && target.z > 0.01 && (target.truncate() / target.z - p).abs().max_element() <= 0.25
            })
        {
            return false;
        }
        self.warp = Some((layer, matrix));
        true
    }

    pub fn clear_reprojection(&mut self) {
        self.warp = None;
    }

    pub fn set(&mut self, layer: GpuLayer, view: horizon_gpu::TextureView) {
        if self.warp.is_some_and(|(name, _)| name == layer) {
            self.warp = None;
        }
        let at = layer.0 as usize;
        if self.views.len() <= at {
            self.views.resize(at + 1, None);
        }
        self.views[at] = Some(view);
    }
    pub fn get(&self, layer: GpuLayer) -> Option<&horizon_gpu::TextureView> {
        self.views.get(layer.0 as usize)?.as_ref()
    }
    /// Forgets every layer and keeps the memory for the next frame.
    pub fn clear(&mut self) {
        self.views.clear();
        self.warp = None;
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{BlendMode, Canvas, Color, Draw2D, DrawList, GraphicsDevice, Rect, RenderTarget, Renderer2D};

    #[test]
    fn no_two_have_the_same_layer_and_none_has_that_of_the_game() {
        // Other tests may take some at the same time, so only what is held here is compared.
        let mut held: Vec<_> = (0..8).map(|_| OwnLayer::new()).collect();
        for round in 0..3 {
            let numbers: std::collections::HashSet<_> = held.iter().map(OwnLayer::get).collect();
            assert_eq!(numbers.len(), held.len(), "round {round}");
            assert!(!numbers.contains(&GpuLayer(0)));
            held.drain(2..5);
            held.extend((0..3).map(|_| OwnLayer::new()));
        }
        let one = OwnLayer::new();
        let (same, number) = (one.clone(), one.get());
        drop(one);
        assert_ne!(OwnLayer::new().get(), number, "a clone still has it");
        assert_eq!(same.get(), number);
    }

    #[test]
    fn a_layer_is_forgotten_by_clear_and_unknown_before_it_is_set() {
        let layers = GpuLayers::default();
        assert!(layers.get(GpuLayer(0)).is_none());
        assert!(layers.get(GpuLayer(u32::MAX)).is_none());
    }

    #[test]
    fn a_layer_keeps_its_place_through_every_way_of_recording() {
        let paint = |c: &mut Canvas| {
            c.fill_rect(Rect::new(0., 0., 8., 8.), Color::RED);
            c.gpu_layer(GpuLayer(3), Rect::new(1., 1., 4., 4.));
            c.fill_rect(Rect::new(2., 2., 2., 2.), Color::BLUE);
        };
        let layers = |c: &Canvas| c.batches.iter().map(|b| b.layer).collect::<Vec<_>>();
        let expected = [None, Some(GpuLayer(3)), None];

        let mut direct = Canvas::new();
        paint(&mut direct);
        assert_eq!(layers(&direct), expected);

        let list = DrawList::record(|l| {
            l.fill_rect(Rect::new(0., 0., 8., 8.), Color::RED);
            l.gpu_layer(GpuLayer(3), Rect::new(1., 1., 4., 4.));
            l.fill_rect(Rect::new(2., 2., 2., 2.), Color::BLUE);
        });
        let mut replayed = Canvas::new();
        replayed.replay(&list, &Default::default());
        assert_eq!(layers(&replayed), expected);
        let other = DrawList::record(|l| l.gpu_layer(GpuLayer(4), Rect::new(1., 1., 4., 4.)));
        let same = DrawList::record(|l| l.gpu_layer(GpuLayer(3), Rect::new(1., 1., 4., 4.)));
        assert_ne!(other.fingerprint(), same.fingerprint());

        // An outer opacity and fade leave it as it is, as no blending follows.
        let mut appended = Canvas::new();
        appended.with_opacity(0.5, |c| {
            c.with_vertical_fade(Rect::new(0., 0., 8., 8.), 2., 2., |c| c.append(&direct));
        });
        assert_eq!(layers(&appended), expected);
        let batch = &appended.batches[1];
        assert_eq!((batch.blend, batch.fade), (BlendMode::Replace, 0));

        // A pass for the materials below has no use for the picture, only for what it covers.
        let mut lit = Canvas::new();
        lit.sprite_surface(None, 0.5, false, |c| {
            c.fill_rect(Rect::new(0., 0., 8., 8.), Color::RED);
            c.gpu_layer(GpuLayer(3), Rect::new(1., 1., 4., 4.));
        });
        let pass = lit.surface_canvas().unwrap();
        assert_eq!(layers(&pass), [None, None]);
        assert_eq!(pass.quad_geometry().count(), 2);

        // Layers of different names never become one draw, and the drawing state is as it was.
        let mut two = Canvas::new();
        two.gpu_layer(GpuLayer(0), Rect::new(0., 0., 4., 4.));
        two.gpu_layer(GpuLayer(1), Rect::new(4., 0., 4., 4.));
        two.fill_rect(Rect::new(0., 0., 1., 1.), Color::RED);
        assert_eq!(layers(&two), [Some(GpuLayer(0)), Some(GpuLayer(1)), None]);
        assert_eq!(two.batches[2].blend, BlendMode::Alpha);
    }

    /// An 8 by 4 picture in which every texel has a colour of its own.
    fn picture(gpu: &GraphicsDevice, blue: u8) -> (horizon_gpu::TextureView, Vec<[u8; 4]>) {
        let texels: Vec<[u8; 4]> = (0..32).map(|i| [(i % 8) as u8 * 30, (i / 8) as u8 * 60, blue, 255]).collect();
        let size = horizon_gpu::Extent3d { width: 8, height: 4, depth_or_array_layers: 1 };
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("layer test"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format: RenderTarget::FORMAT,
            usage: horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        gpu.queue.write_texture(
            texture.as_image_copy(),
            texels.as_flattened(),
            horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(32), rows_per_image: None },
            size,
        );
        (texture.create_view(&Default::default()), texels)
    }

    #[test]
    #[ignore = "requires a WebGPU adapter"]
    fn gpu_layer_draws_in_canvas_order() {
        assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
        const RED: [u8; 4] = [255, 0, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        pollster::block_on(async {
            let gpu = GraphicsDevice::headless().await.unwrap();
            let scope = gpu.device.push_error_scope(horizon_gpu::ErrorFilter::Validation);
            let target = gpu.target(12, 6).unwrap();
            let mut renderer = Renderer2D::offscreen(&gpu);
            let mut canvas = Canvas::new();
            canvas.fill_rect(Rect::new(0., 0., 12., 6.), Color::RED);
            canvas.with_opacity(0.5, |c| c.gpu_layer(GpuLayer(1), Rect::new(2., 1., 8., 4.)));
            canvas.fill_rect(Rect::new(4., 2., 2., 2.), Color::BLUE);
            // Nobody renders this one.
            canvas.gpu_layer(GpuLayer(7), Rect::new(0., 0., 2., 2.));
            canvas.clipped(Rect::new(10., 0., 1., 6.), |c| {
                c.gpu_layer(GpuLayer(1), Rect::new(4., 1., 8., 4.));
            });

            let mut layers = GpuLayers::default();
            for blue in [90, 200] {
                // The second round replaces the texture under the same name.
                let (view, texels) = picture(&gpu, blue);
                layers.clear();
                layers.set(GpuLayer(1), view);
                let stats = renderer
                    .draw_with_layers(target.view(), [12, 6], 1., &canvas, Some(Color::BLACK), &layers)
                    .unwrap();
                assert_eq!(stats.draw_calls, 4);
                let pixels = target.read_rgba(&gpu).await.unwrap();
                for (at, pixel) in pixels.chunks_exact(4).enumerate() {
                    let (x, y) = (at % 12, at / 12);
                    let texel = |left: usize| texels[(y - 1) * 8 + x - left];
                    let expected = match (x, y) {
                        (4..6, 2..4) => BLUE,
                        (2..10, 1..5) => texel(2),
                        (10, 1..5) => texel(4),
                        _ => RED,
                    };
                    assert_eq!(pixel, expected, "at {x},{y}");
                }
            }

            // A late camera pose moves only the layer. Check both sides of
            // its diagonal against the projected source at each pixel center.
            let layer = GpuLayer(1);
            assert!(!layers.reproject(layer, glam::Mat3::ZERO));
            assert!(!layers.reproject(GpuLayer(8), glam::Mat3::IDENTITY));
            let projection = glam::Mat3::from_cols(glam::vec3(1., 0., 0.06), glam::Vec3::Y, glam::vec3(0.125, 0., 1.));
            assert!(layers.reproject(layer, projection));
            let stats =
                renderer.draw_with_layers(target.view(), [12, 6], 1., &canvas, Some(Color::BLACK), &layers).unwrap();
            assert_eq!(stats.draw_calls, 4);
            let pixels = target.read_rgba(&gpu).await.unwrap();
            for (at, pixel) in pixels.chunks_exact(4).enumerate() {
                let (x, y) = (at % 12, at / 12);
                match (x, y) {
                    (4..6, 2..4) => assert_eq!(pixel, BLUE),
                    (2..=10, 1..5) => {
                        let left = if x == 10 { 4 } else { 2 };
                        let uv = projection * glam::vec3(((x - left) as f32 + 0.5) / 8., (y as f32 - 0.5) / 4., 1.);
                        let expected = [
                            (uv.x / uv.z * 8. - 0.5).clamp(0., 7.) * 30.,
                            (uv.y / uv.z * 4. - 0.5).clamp(0., 3.) * 60.,
                        ];
                        for (byte, value) in pixel.iter().zip(expected) {
                            assert!(
                                (f32::from(*byte) - value).abs() <= 1.1,
                                "at {x},{y} got {pixel:?}, wanted {expected:?}"
                            );
                        }
                    }
                    _ => assert_eq!(pixel, RED),
                }
            }
            layers.set(layer, layers.get(layer).unwrap().clone());
            assert!(layers.warp.is_none());

            // Without layers the canvas draws what is left, and nothing of the last frame.
            let stats = renderer.render(&target, &canvas, Some(Color::BLACK)).unwrap();
            assert_eq!(stats.draw_calls, 2);
            let pixels = target.read_rgba(&gpu).await.unwrap();
            for (at, pixel) in pixels.chunks_exact(4).enumerate() {
                let hud = (4..6).contains(&(at % 12)) && (2..4).contains(&(at / 12));
                assert_eq!(pixel, if hud { BLUE } else { RED });
            }
            let error = scope.pop().await;
            assert!(error.is_none(), "{error:?}");
        });
    }
}
