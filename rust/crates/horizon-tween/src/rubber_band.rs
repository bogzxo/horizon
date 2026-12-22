/// AppKit / UIKit hyperbolic rubber-band resistance helpers for elastic overscroll
/// and direct-manipulation bounds.
pub struct UIRubberBand;

impl UIRubberBand {
    /// Default AppKit and UIKit rubber-band resistance coefficient.
    pub const DEFAULT_COEFF: f32 = 0.55;

    /// Maps a raw overscroll pull `offset` past the end of a view `extent` units long
    /// to its asymptotically bounded visual displacement.
    pub fn clamp(offset: f32, extent: f32, coeff: f32) -> f32 {
        if offset == 0.0 || !offset.is_finite() {
            return 0.0;
        }
        let d = extent.max(1.0);
        let c = coeff.max(0.001);
        offset.signum() * (1.0 - 1.0 / (offset.abs() * c / d + 1.0)) * d
    }

    /// Inverse of [`Self::clamp`]: recovers the raw pull corresponding to a visual `stretch`.
    pub fn unclamp(stretch: f32, extent: f32, coeff: f32) -> f32 {
        if stretch == 0.0 || !stretch.is_finite() {
            return 0.0;
        }
        let d = extent.max(1.0);
        let c = coeff.max(0.001);
        let part = (stretch.abs() / d).min(0.99);
        stretch.signum() * d / c * (1.0 / (1.0 - part) - 1.0)
    }
}
