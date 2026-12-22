/// Pure allocation-free cosine-bell magnification helper for dock-style icon strips.
pub struct UIDockMagnifier;

impl UIDockMagnifier {
    pub const DEFAULT_RADIUS_PX: f32 = 68.0;
    pub const DEFAULT_MAX_BOOST: f32 = 0.24;

    /// Computes a smooth cosine-bell scale factor using default radius/boost.
    pub fn scale(distance_px: f32) -> f32 {
        Self::scale_for_distance(
            distance_px,
            Self::DEFAULT_RADIUS_PX,
            Self::DEFAULT_MAX_BOOST,
        )
    }

    /// Computes a smooth cosine-bell scale factor for an item at `distance_px` from the pointer.
    /// Returns `1.0` outside `radius_px` or when magnification is disabled.
    pub fn scale_for_distance(distance_px: f32, radius_px: f32, max_boost: f32) -> f32 {
        let distance = distance_px.abs();
        if !(radius_px > 0.0) || !(max_boost > 0.0) || !(distance < radius_px) {
            return 1.0;
        }
        1.0 + max_boost * (0.5 * (1.0 + (std::f32::consts::PI * (distance / radius_px)).cos()))
    }
}
