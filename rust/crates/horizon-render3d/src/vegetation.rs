//! Streaming distances in metres and geometry budgets for a view with vegetation.
use crate::api::Settings3D;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vegetation {
    /// Fraction of the seeded understory patches to include in a near cell.
    pub understory: f32,
    pub individual: f32,
    pub groups: f32,
    /// Keep grouped tree bricks after the undergrowth falls below a few pixels.
    pub crowns: f32,
    pub canopy: f32,
    pub brick_px: f32,
    /// Target for the visible list. Its physical capacity stays the same for all views.
    pub clusters: u32,
    pub(crate) forest_level: u32,
    pub(crate) leaf_error: f32,
    error: f32,
    triangles: u32,
    falloff: f32,
}

impl Vegetation {
    pub fn for_foliage(amount: f32) -> Self {
        // Match the four foliage presets, before the scene multiplies the amount.
        let (individual, groups, canopy, brick_px, clusters, forest_level, leaf_error, error, triangles, falloff) = if amount > 1.5 {
            (256., 2048., 3072., 1.5, 400_000, 2, 1., 0.6, 13_000_000, 0.)
        } else if amount >= 0.8 {
            // Spend the same list on finer leaves close up. Beyond this distance
            // the sampled canopy is cheaper than retaining every grove. Growing
            // error with distance would multiply the pixel limit a second time.
            // The old 190k soft limit engaged the emergency LOD path while
            // the visible list was less than a third full. That path also
            // relaxes the brick limit, even with all pages resident.
            (80., 768., 2304., 1.35, 348_000, 4, 2., 1.1, 4_500_000, 0.)
        } else if amount >= 0.5 {
            (80., 704., 1792., 2.75, 136_000, 5, 2., 1.25, 3_000_000, 560.)
        } else {
            (80., 640., 1280., 3., 96_000, 6, 3., 1., 2_000_000, 420.)
        };
        let crowns = if amount > 1.5 {
            2240.0
        } else if amount >= 0.8 {
            1984.0
        } else {
            groups
        };
        let understory = if amount > 1.5 { 1.0 } else if amount >= 0.8 { 0.6 } else if amount >= 0.5 { 0.45 } else { 0.3 };
        Self { understory, individual, groups, crowns, canopy, brick_px, clusters, forest_level, leaf_error, error, triangles, falloff }
    }

    /// Match the projected size of a 2 m crown sample at the handover.
    /// Reserve a cell for the transition and never grow past the tile budget.
    pub fn projected(mut self, height: u32, fov: f32) -> Self {
        if self.crowns > self.groups && height > 0 && (1.0..179.0).contains(&fov) {
            let focal = 0.5 * height as f32 / (fov.to_radians() * 0.5).tan();
            let distance = (2.0 * focal / 32.0).ceil() * 32.0;
            self.crowns = distance.clamp(self.groups + 128.0, self.canopy - 64.0);
        }
        self
    }

    pub fn apply(self, settings: &mut Settings3D) {
        settings.vegetation = Some(self);
        // Visible crowns, grass and individual leaves share the Bend depth sweep. Scene and
        // user overrides are applied after this preset, so an explicit Off still wins.
        settings.contact_shadows = true;
        settings.threshold_px = self.error;
        settings.triangle_budget = self.triangles;
        settings.lod_distance = self.falloff;
        settings.coarser_leaves = self.falloff > 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distant_crowns_follow_the_projection_within_the_working_set() {
        let tier = Vegetation::for_foliage(1.0);
        let full = tier.projected(1080, 56.0);
        assert!(full.crowns > tier.projected(720, 56.0).crowns);
        assert!(full.crowns > tier.projected(1080, 90.0).crowns);
        assert!(tier.projected(2160, 20.0).crowns < tier.canopy);
        assert!(tier.projected(360, 120.0).crowns >= tier.groups + 128.0);
        assert_eq!(tier.projected(0, 56.0), tier);
    }

    #[test]
    fn quality_limits_projected_leaf_size_at_every_distance() {
        for amount in [1.0, 2.5] {
            let mut settings = Settings3D::default();
            let tier = Vegetation::for_foliage(amount);
            tier.apply(&mut settings);
            assert!(tier.brick_px <= 1.5);
            assert!(!settings.coarser_leaves);
            assert_eq!(settings.lod_distance, 0.0);
        }
    }

    #[test]
    fn vegetation_presets_keep_the_same_levels_and_leave_room_for_motion() {
        let mut last = 0;
        for (amount, level, leaves) in [(0.35, 6, 3.), (0.6, 5, 2.), (1.0, 4, 2.), (2.5, 2, 1.)] {
            let mut settings = Settings3D::default();
            let tier = Vegetation::for_foliage(amount);
            tier.apply(&mut settings);
            assert!(tier.individual > 64.0 && tier.individual < tier.groups && tier.groups <= tier.crowns && tier.crowns < tier.canopy);
            assert_eq!(tier.forest_level, level);
            assert_eq!(tier.leaf_error, leaves);
            assert!(tier.clusters > last && tier.clusters < horizon_nanite::gpu::VISIBLE_CAP);
            assert!(settings.threshold_px <= tier.brick_px && settings.triangle_budget > 0);
            assert_eq!(settings.vegetation, Some(tier));
            assert!(settings.contact_shadows);
            last = tier.clusters;
        }
    }
}
