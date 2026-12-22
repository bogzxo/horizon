//! SpriteBatchMesh frame items and stencil groups for the shared Canvas instance stream.
use super::{Render2D, SortKey, SpriteFrame, render_settings, submit_paint};
use glam::{Affine2, Vec2};
use horizon_graphics::{BlendMode, Canvas, Color, Rect};
use horizon_scene::{CaptureContext, Captured, Component, DrawContext};
use std::rc::Rc;

/// Local Y-down rectangle plus an affine transform about any desired pivot.
#[derive(Clone, Debug)]
pub struct SpriteMeshItem {
    pub frame: SpriteFrame,
    pub destination: Rect,
    pub transform: Affine2,
    pub tint: Color,
    pub blend: BlendMode,
    pub enabled: bool,
    pub mask: Option<SpriteFrame>,
    pub casts_shadows: bool,
}
impl SpriteMeshItem {
    pub fn new(frame: SpriteFrame, destination: Rect) -> Self {
        Self {
            frame,
            destination,
            transform: Affine2::IDENTITY,
            tint: Color::WHITE,
            blend: BlendMode::Alpha,
            enabled: true,
            mask: None,
            casts_shadows: false,
        }
    }
    fn paint(&self, canvas: &mut Canvas, frame: &SpriteFrame, mask: bool) {
        if !self.enabled || frame.frame_size.min_element() <= 0. {
            return;
        }
        let scale = self.destination.size() / frame.frame_size;
        let rect = Rect::from_min_size(
            self.destination.min() + frame.offset * scale,
            frame.source.size() * scale,
        );
        canvas.transformed(self.transform, |canvas| {
            canvas.blended(if mask { BlendMode::Alpha } else { self.blend }, |canvas| {
                canvas.sprite(
                    frame.texture.image(),
                    frame.source,
                    rect,
                    if mask { Color::WHITE } else { self.tint },
                )
            })
        });
    }
}
/// Retains a frame until replaced. A queued draw holds its own immutable
/// snapshot, so the next frame can edit items without changing a pending draw.
#[derive(Clone, Default)]
pub struct SpriteBatchMesh {
    items: Rc<Vec<SpriteMeshItem>>,
    revision: u64,
    pub layer: i32,
    pub order: i32,
}
pub type SpriteBatchMeshComponent = SpriteBatchMesh;
impl SpriteBatchMesh {
    pub fn new() -> Self {
        Self::with_capacity(256)
    }
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: Rc::new(Vec::with_capacity(capacity)),
            ..Self::default()
        }
    }
    pub fn items(&self) -> &[SpriteMeshItem] {
        &self.items
    }
    pub fn begin_items(&mut self) -> &mut Vec<SpriteMeshItem> {
        self.revision = 0;
        if Rc::strong_count(&self.items) > 1 {
            self.items = Rc::new(Vec::with_capacity(self.items.len()));
        }
        let items = Rc::get_mut(&mut self.items).unwrap();
        items.clear();
        items
    }
    /// Nonzero revisions identify all authored item data. Check both texture
    /// identities independently because asset reload can replace either one.
    pub fn set_items(&mut self, revision: u64, items: &[SpriteMeshItem]) -> bool {
        if revision != 0
            && self.revision == revision
            && self.items.len() == items.len()
            && self.items.iter().zip(items).all(|(a, b)| {
                a.frame.texture == b.frame.texture
                    && a.mask.as_ref().map(|v| &v.texture) == b.mask.as_ref().map(|v| &v.texture)
            })
        {
            return false;
        }
        self.begin_items().extend_from_slice(items);
        self.revision = revision;
        true
    }
    pub fn trim_excess(&mut self, target: usize) {
        Rc::make_mut(&mut self.items).shrink_to(target);
    }
    pub fn draw_items(&self, canvas: &mut Canvas, first: usize, count: usize, model: Affine2) {
        let Some(run) = self.items.get(first..first.saturating_add(count)) else {
            return;
        };
        canvas.transformed(model, |canvas| {
            let colors = |canvas: &mut Canvas| {
                for item in run {
                    item.paint(canvas, &item.frame, false);
                }
            };
            if run.iter().any(|i| i.enabled && i.mask.is_some()) {
                canvas.masked(
                    |canvas| {
                        for item in run {
                            if let Some(mask) = &item.mask {
                                item.paint(canvas, mask, true);
                            }
                        }
                    },
                    colors,
                );
            } else {
                colors(canvas);
            }
        });
    }
}
impl Component for SpriteBatchMesh {
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        self.paint(ctx, render_settings(ctx));
    }

    /// Keeps the items as they are. They are shared copy on write, so later edits to the mesh
    /// leave the held ones as they were and holding copies nothing.
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        if self.items.is_empty() {
            return None;
        }
        let render = ctx.resources.get::<Render2D>().copied().unwrap_or_default();
        let held = self.clone();
        Some(Captured::new(move |ctx| held.paint(ctx, render)))
    }
}

impl SpriteBatchMesh {
    fn paint(&self, ctx: &mut DrawContext<'_>, render: Render2D) {
        if self.items.is_empty() {
            return;
        }
        let mut model = ctx.transform.affine();
        if render.y_up {
            model *= Affine2::from_scale(Vec2::new(1., -1.));
        }
        #[cfg(feature = "effects")]
        if let Some(frame) = ctx.frame.downcast_mut::<crate::Frame>()
            && let Some((lights, _)) = &mut frame.lighting
        {
            for item in self.items.iter().filter(|v| v.enabled && v.casts_shadows) {
                let matrix = model * item.transform;
                if item.frame.frame_size.min_element() <= 0. {
                    continue;
                }
                let scale = item.destination.size() / item.frame.frame_size;
                let rect = Rect::from_min_size(
                    item.destination.min() + item.frame.offset * scale,
                    item.frame.source.size() * scale,
                );
                item.frame.texture.shadows(
                    lights,
                    item.frame.source,
                    rect,
                    matrix,
                    item.tint.a,
                    0.,
                );
            }
        }
        let key = SortKey::new(self.layer, self.order).with_z(ctx.transform.z_offset);
        let snapshot = self.clone();
        submit_paint(ctx, key, move |canvas| {
            snapshot.draw_items(canvas, 0, snapshot.items.len(), model)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components2d::SpriteTexture;
    use horizon_graphics::Image;
    #[test]
    fn masks_separate_passes_and_revisions_invalidate_on_texture_change() {
        let frame = || SpriteFrame::whole(SpriteTexture::new(Image::solid(Color::WHITE)));
        let mut item = SpriteMeshItem::new(frame(), Rect::new(0., 0., 8., 8.));
        let mut mesh = SpriteBatchMesh::new();
        item.mask = Some(frame());
        assert!(mesh.set_items(1, std::slice::from_ref(&item)));
        assert!(!mesh.set_items(1, std::slice::from_ref(&item)));
        item.mask = Some(frame());
        assert!(mesh.set_items(1, &[item]));
        let snapshot = mesh.clone();
        mesh.begin_items();
        let mut canvas = Canvas::new();
        snapshot.draw_items(&mut canvas, 0, 1, Affine2::IDENTITY);
        assert_eq!((canvas.len(), canvas.batch_count()), (2, 2));
        snapshot.draw_items(&mut canvas, 1, 1, Affine2::IDENTITY);
        assert_eq!(canvas.len(), 2);
        assert!(mesh.items().is_empty());
    }
}
