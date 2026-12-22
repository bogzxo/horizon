use glam::{Affine2, Vec2};
use horizon_camera::Camera2D;
use horizon_core::Rect;
use horizon_scene::{EntityId, Spatial, World};

/// A projection with a dimension-specific world position and a shared viewport space.
pub trait Projection {
    type Position;
    fn project(&self, world: Self::Position, viewport: Rect) -> Vec2;
    fn unproject(&self, screen: Vec2, viewport: Rect) -> Self::Position;
}

impl Projection for Camera2D {
    type Position = Vec2;

    fn project(&self, world: Vec2, viewport: Rect) -> Vec2 {
        self.world_to_screen(world, viewport)
    }

    fn unproject(&self, screen: Vec2, viewport: Rect) -> Vec2 {
        self.screen_to_world(screen, viewport)
    }
}

/// Point and area selection in the picker's coordinate system.
pub trait Pick {
    fn pick_point(&self, point: Vec2) -> Vec<EntityId>;
    fn pick_rect(&self, rect: Rect) -> Vec<EntityId>;
}

/// Immutable entity bounds for the 2D scene, ordered front to back.
#[derive(Clone, Debug, Default)]
pub struct Pick2D {
    items: Vec<(EntityId, Affine2)>,
}

impl Pick2D {
    /// Use identity for world coordinates or the camera transform for viewport coordinates.
    pub fn extract(world: &World, projection: Affine2) -> Self {
        let mut items = Vec::new();
        for (id, entity) in world.iter() {
            if !matches!(entity.spatial(), Spatial::D2(_)) {
                continue;
            }
            if !world.hierarchy_enabled(id) {
                continue;
            }
            let Some(transform) = world.transform(id) else {
                continue;
            };
            let model = projection * transform.model();
            let determinant = model.matrix2.determinant();
            if determinant.is_finite()
                && determinant.abs() > f32::EPSILON
                && model.translation.is_finite()
            {
                items.push((id, model, transform.z_offset));
            }
        }
        items.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| b.0.cmp(&a.0)));
        Self {
            items: items
                .into_iter()
                .map(|(id, model, _)| (id, model))
                .collect(),
        }
    }
}

impl Pick for Pick2D {
    fn pick_point(&self, point: Vec2) -> Vec<EntityId> {
        let quad = Rect::new(-0.5, -0.5, 1., 1.);
        self.items
            .iter()
            .filter_map(|(id, model)| {
                quad.contains(model.inverse().transform_point2(point))
                    .then_some(*id)
            })
            .collect()
    }

    fn pick_rect(&self, rect: Rect) -> Vec<EntityId> {
        if rect.is_empty() {
            return Vec::new();
        }
        self.items
            .iter()
            .filter_map(|(id, model)| {
                let center = model.translation;
                let x = model.matrix2.x_axis * 0.5;
                let y = model.matrix2.y_axis * 0.5;
                let displacement = center - rect.center();
                let half = rect.size() * 0.5;
                let overlaps = [Vec2::X, Vec2::Y, x.perp(), y.perp()]
                    .into_iter()
                    .all(|axis| {
                        displacement.dot(axis).abs()
                            < x.dot(axis).abs() + y.dot(axis).abs() + half.dot(axis.abs())
                    });
                overlaps.then_some(*id)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entity_in_3d_is_not_picked_in_2d() {
        let mut world = World::new();
        let flat = world.spawn("flat");
        let solid = world.spawn("solid");
        world.set_spatial(solid, Spatial::D3(horizon_scene::Transform3D::default()));
        assert_eq!(Pick2D::extract(&world, Affine2::IDENTITY).pick_point(Vec2::ZERO), [flat]);
    }
}
