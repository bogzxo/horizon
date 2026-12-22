use glam::Vec2;

/// An axis-aligned box collider for particle collision tests.
#[derive(Debug, Clone, Copy, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct BoxCollider {
    /// Minimum corner (smaller x/y).
    pub min: Vec2,
    /// Maximum corner (larger x/y).
    pub max: Vec2,
}

impl BoxCollider {
    /// Creates a box from min/max corners, normalizing if needed.
    pub fn new(a: Vec2, b: Vec2) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }

    /// Creates a box from center and half extents.
    pub fn from_center_half_extents(center: Vec2, half_extents: Vec2) -> Self {
        let half = half_extents.abs();
        Self {
            min: center - half,
            max: center + half,
        }
    }

    /// Returns true if the point is inside or on the box.
    pub fn contains_point(self, point: Vec2) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }

    /// Returns the closest point on/in the box to `point`.
    pub fn closest_point(self, point: Vec2) -> Vec2 {
        point.clamp(self.min, self.max)
    }

    /// Tests a point (optionally inflated by `radius`) against this box.
    ///
    /// Returns `Some(Collision)` when the point is inside the inflated box, with a normal pointing
    /// out of the box and a penetration depth.
    pub fn collide_point(self, point: Vec2, radius: f32) -> Option<Collision> {
        let radius = radius.max(0.0);
        let expanded = Self {
            min: self.min - Vec2::splat(radius),
            max: self.max + Vec2::splat(radius),
        };
        if !expanded.contains_point(point) {
            return None;
        }

        let left = point.x - expanded.min.x;
        let right = expanded.max.x - point.x;
        let bottom = point.y - expanded.min.y;
        let top = expanded.max.y - point.y;

        let min_penetration = left.min(right).min(bottom).min(top);
        let normal = if min_penetration == left {
            Vec2::NEG_X
        } else if min_penetration == right {
            Vec2::X
        } else if min_penetration == bottom {
            Vec2::NEG_Y
        } else {
            Vec2::Y
        };

        Some(Collision {
            normal,
            penetration: min_penetration,
        })
    }
}

/// The result of a particle collision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Collision {
    /// Unit normal pointing out of the collider.
    pub normal: Vec2,
    /// How far the particle penetrated the collider.
    pub penetration: f32,
}

impl Collision {
    /// Resolves a position and velocity against this collision.
    ///
    /// `restitution` controls bounciness (0 = stop, 1 = full bounce).
    /// `friction` dampens tangential velocity (0 = no friction, 1 = full stop).
    pub fn resolve(
        self,
        position: Vec2,
        velocity: Vec2,
        restitution: f32,
        friction: f32,
    ) -> (Vec2, Vec2) {
        let restitution = restitution.clamp(0.0, 1.0);
        let friction = friction.clamp(0.0, 1.0);
        let pos = position + self.normal * self.penetration;

        let vn = velocity.dot(self.normal);
        let mut vel = velocity;
        if vn < 0.0 {
            // Reflect normal component.
            vel -= self.normal * ((1.0 + restitution) * vn);
        }
        // Apply friction to tangential component.
        let tangent = vel - self.normal * vel.dot(self.normal);
        vel -= tangent * friction;
        (pos, vel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_point_inside() {
        let b = BoxCollider::new(Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0));
        assert!(b.contains_point(Vec2::new(5.0, 5.0)));
        assert!(b.contains_point(Vec2::new(0.0, 0.0)));
        assert!(!b.contains_point(Vec2::new(-1.0, 5.0)));
    }

    #[test]
    fn collide_point_returns_normal_outward() {
        let b = BoxCollider::new(Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0));
        let hit = b.collide_point(Vec2::new(1.0, 5.0), 0.0).unwrap();
        assert_eq!(hit.normal, Vec2::NEG_X);
        assert!((hit.penetration - 1.0).abs() < 1e-6);

        let hit = b.collide_point(Vec2::new(9.0, 5.0), 0.0).unwrap();
        assert_eq!(hit.normal, Vec2::X);
    }

    #[test]
    fn resolve_bounces_velocity() {
        let collision = Collision {
            normal: Vec2::Y,
            penetration: 0.5,
        };
        let (pos, vel) = collision.resolve(Vec2::new(0.0, -0.5), Vec2::new(2.0, -3.0), 1.0, 0.0);
        assert!((pos.y - 0.0).abs() < 1e-6);
        assert!((vel.y - 3.0).abs() < 1e-6);
        assert!((vel.x - 2.0).abs() < 1e-6);
    }
}
