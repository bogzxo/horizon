use glam::{Affine2, Vec2};
use horizon_core::{Origin, threading::Blendable};

/// Local pose in a right-handed 2D world. A sprite's size and pivot affect its
/// unit quad only. They never stretch or displace child transforms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform2D {
    pub position: Vec2,
    pub rotation: f32,
    pub scale: Vec2,
    pub size: Vec2,
    pub origin: Origin,
    pub z_offset: f32,
    pub inherit_parent: bool,
    pub epoch: u32,
}
impl Default for Transform2D {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            rotation: 0.,
            scale: Vec2::ONE,
            size: Vec2::ONE,
            origin: Origin::Center,
            z_offset: 0.,
            inherit_parent: true,
            epoch: 0,
        }
    }
}
impl Transform2D {
    pub fn at(position: Vec2) -> Self {
        Self {
            position,
            ..Self::default()
        }
    }
    pub fn snap(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    pub fn affine(self) -> Affine2 {
        Affine2::from_scale_angle_translation(self.scale, self.rotation.to_radians(), self.position)
    }
    pub fn model(self) -> Affine2 {
        let origin = (Vec2::splat(0.5) - self.origin.factor()) * Vec2::new(1., -1.);
        self.affine() * Affine2::from_scale(self.size) * Affine2::from_translation(origin)
    }
    pub fn transform_point(self, point: Vec2) -> Vec2 {
        self.affine().transform_point2(point)
    }
    pub fn inverse_transform_point(self, world: Vec2) -> Vec2 {
        let p = Affine2::from_angle(-self.rotation.to_radians())
            .transform_vector2(world - self.position);
        let safe = Vec2::select(
            self.scale.abs().cmpgt(Vec2::splat(1e-6)),
            self.scale,
            Vec2::ONE,
        );
        p / safe
    }
    pub fn set_position_relative_to_origin(&mut self, top_left: Vec2) {
        self.position = top_left + self.size * Vec2::new(0.5, -0.5);
    }
    pub fn under(self, parent: Self) -> Self {
        if !self.inherit_parent {
            return self;
        }
        Self {
            position: parent.transform_point(self.position),
            rotation: parent.rotation + self.rotation,
            scale: self.scale * parent.scale,
            ..self
        }
    }
}
impl Blendable for Transform2D {
    fn blend(from: Self, to: Self, t: f32) -> Self {
        if from.epoch != to.epoch {
            return to;
        }
        let turn = (to.rotation - from.rotation + 180.).rem_euclid(360.) - 180.;
        Self {
            position: from.position.lerp(to.position, t),
            rotation: from.rotation + turn * t,
            scale: from.scale.lerp(to.scale, t),
            size: from.size.lerp(to.size, t),
            ..to
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pivot_is_local_to_the_sprite() {
        let parent = Transform2D {
            position: Vec2::new(10., 10.),
            scale: Vec2::new(2., 3.),
            rotation: 90.,
            size: Vec2::splat(100.),
            origin: Origin::TopLeft,
            ..Default::default()
        };
        let child = Transform2D::at(Vec2::new(1., 2.)).under(parent);
        assert!(child.position.distance(Vec2::new(4., 12.)) < 1e-4);
        assert!(
            parent
                .inverse_transform_point(child.position)
                .distance(Vec2::new(1., 2.))
                < 1e-4
        );
        assert!(
            parent
                .model()
                .transform_point2(Vec2::new(-0.5, 0.5))
                .distance(parent.position)
                < 1e-4
        );
    }
}
