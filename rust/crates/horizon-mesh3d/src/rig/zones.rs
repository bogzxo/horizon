//! The zones of a body. What clothes cover of it needn't be drawn, and they say so zone by zone.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::{Influence, Rig};

/// A part of a body as files name it. Both sides belong to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BodyRegion {
    Head,
    Neck,
    Chest,
    Belly,
    Hips,
    Buttocks,
    UpperArms,
    Forearms,
    Hands,
    Thighs,
    Calves,
    Feet,
}

impl BodyRegion {
    pub const ALL: [Self; 12] = [
        Self::Head,
        Self::Neck,
        Self::Chest,
        Self::Belly,
        Self::Hips,
        Self::Buttocks,
        Self::UpperArms,
        Self::Forearms,
        Self::Hands,
        Self::Thighs,
        Self::Calves,
        Self::Feet,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Neck => "neck",
            Self::Chest => "chest",
            Self::Belly => "belly",
            Self::Hips => "hips",
            Self::Buttocks => "buttocks",
            Self::UpperArms => "upper_arms",
            Self::Forearms => "forearms",
            Self::Hands => "hands",
            Self::Thighs => "thighs",
            Self::Calves => "calves",
            Self::Feet => "feet",
        }
    }

    /// Whether it is there on the left and on the right.
    pub const fn has_sides(self) -> bool {
        matches!(self, Self::UpperArms | Self::Forearms | Self::Hands | Self::Thighs | Self::Calves | Self::Feet)
    }

    /// Bands of each side. Those of the trunk are counted from below, and those of a limb from the trunk on.
    pub const fn bands(self) -> u8 {
        match self {
            Self::Hips | Self::Buttocks | Self::UpperArms | Self::Forearms | Self::Thighs | Self::Calves => 4,
            Self::Chest | Self::Belly => 2,
            _ => 1,
        }
    }

    const fn original_zones(self) -> u8 {
        match self {
            Self::Hips | Self::Buttocks => 1,
            _ => self.bands() * if self.has_sides() { 2 } else { 1 },
        }
    }

    /// The number of its first zone.
    const fn first(self) -> u8 {
        let (mut at, mut first) = (0, 0);
        while at < self as usize {
            first += Self::ALL[at].original_zones();
            at += 1;
        }
        first
    }
}

/// A band of a region on one side. Files of cooked meshes keep the number, so the order stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BodyZone(u8);

impl BodyZone {
    /// The original 44 numbers, six new hip bands, and the reserved bit at 47.
    pub const COUNT: u8 = 51;

    /// The last band for any that is higher. The side counts only for regions that have some.
    pub const fn new(region: BodyRegion, is_left: bool, band: u8) -> Self {
        let bands = region.bands();
        let band = if band < bands { band } else { bands - 1 };
        Self(match (region, band) {
            (BodyRegion::Hips, 1..=3) => 43 + band,
            (BodyRegion::Buttocks, 1..=3) => 47 + band,
            _ => region.first() + band + if region.has_sides() && !is_left { bands } else { 0 },
        })
    }

    pub const fn number(self) -> u8 {
        self.0
    }

    pub fn region(self) -> BodyRegion {
        match self.0 {
            44..=46 => return BodyRegion::Hips,
            48..=50 => return BodyRegion::Buttocks,
            _ => {}
        }
        let mut regions = BodyRegion::ALL.into_iter().rev();
        regions.find(|region| region.first() <= self.0).unwrap_or(BodyRegion::Head)
    }

    /// An individual band as a garment file writes it, for example `calves.left.2`.
    pub fn name(self) -> String {
        let region = self.region();
        let sides: &[bool] = if region.has_sides() { &[true, false] } else { &[true] };
        for &left in sides {
            for band in 0..region.bands() {
                if Self::new(region, left, band) != self {
                    continue;
                }
                let region_name = region.name();
                let number = band + 1;
                return if region.has_sides() {
                    let side = if left { "left" } else { "right" };
                    format!("{region_name}.{side}.{number}")
                } else if region.bands() > 1 {
                    format!("{region_name}.{number}")
                } else {
                    region_name.to_owned()
                };
            }
        }
        region.name().to_owned()
    }

    fn named(name: &str) -> Option<Self> {
        let (region, rest) = name.split_once('.')?;
        let region = BodyRegion::ALL.into_iter().find(|part| part.name() == region)?;
        let (left, band) = if region.has_sides() {
            let (side, band) = rest.split_once('.')?;
            let left = match side { "left" => true, "right" => false, _ => return None };
            (left, band)
        } else if region.bands() > 1 {
            (true, rest)
        } else {
            return None;
        };
        let [digit] = band.as_bytes() else { return None };
        let band = digit.checked_sub(b'1')?;
        (band < region.bands()).then(|| Self::new(region, left, band))
    }
}

/// Zones of a body, a bit for each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BodyZones(pub u64);

impl BodyZones {
    pub const NONE: Self = Self(0);
    pub const ALL: Self = Self(((1 << BodyZone::COUNT) - 1) & !Self::OTHER.0);
    /// What belongs to no zone, such as hair. Nothing covers it.
    pub const OTHER: Self = Self(1 << 47);
    /// Bits in each GPU word.
    const WORD_BITS: u32 = 24;

    pub const fn of(region: BodyRegion) -> Self {
        let (mut all, mut band) = (Self::NONE, 0);
        while band < region.bands() {
            all = all.with(BodyZone::new(region, true, band)).with(BodyZone::new(region, false, band));
            band += 1;
        }
        all
    }

    /// A region by its name in files, or several: `torso` is chest and belly, `arms` and `legs` have both of their parts without hands
    /// and feet. An individual band can also be named.
    pub fn named(name: &str) -> Option<Self> {
        let joined = |regions: &[BodyRegion]| regions.iter().fold(Self::NONE, |all, region| all | Self::of(*region));
        Some(match name {
            "torso" => joined(&[BodyRegion::Chest, BodyRegion::Belly]),
            "arms" => joined(&[BodyRegion::UpperArms, BodyRegion::Forearms]),
            "legs" => joined(&[BodyRegion::Thighs, BodyRegion::Calves]),
            _ => match BodyRegion::ALL.into_iter().find(|region| region.name() == name) {
                Some(region) => Self::of(region),
                None => Self::NONE.with(BodyZone::named(name)?),
            },
        })
    }

    pub const fn with(self, zone: BodyZone) -> Self {
        Self(self.0 | 1 << zone.0)
    }

    pub const fn has(self, zone: BodyZone) -> bool {
        zone.0 < BodyZone::COUNT && self.0 >> zone.0 & 1 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether all of these are among the others.
    pub const fn are_in(self, others: Self) -> bool {
        self.0 & !others.0 == 0
    }

    /// The only zone, if it is one.
    pub const fn single(self) -> Option<BodyZone> {
        if self.0.count_ones() == 1 && self.0 & Self::ALL.0 != 0 { Some(BodyZone(self.0.trailing_zeros() as u8)) } else { None }
    }

    pub fn bands(self) -> impl Iterator<Item = BodyZone> {
        (0..BodyZone::COUNT).filter_map(move |bit| Self(self.0 & (1 << bit)).single())
    }

    /// Whole numbers below 2^24, which are exact as `f32`, for the graphics card.
    pub fn words(self) -> [f32; 3] {
        let mask = (1 << Self::WORD_BITS) - 1;
        [0, Self::WORD_BITS, Self::WORD_BITS * 2].map(|shift| (self.0 >> shift & mask) as f32)
    }
}

impl std::ops::BitOr for BodyZones {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// How the bands of a bone are divided at rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum BandLayout {
    #[default]
    Even,
    /// The two bands nearest the wrist or ankle each take this fraction of the limb.
    Cuff { fraction: f32 },
    /// Vertical bands centred at the hip. The first bands are in front, the rest behind.
    Hip { step: Vec3 },
    /// Equal bands read from a mesh cooked before hips and cuffs were split.
    LegacyEven,
}

/// The zones that a bone goes through.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoneZones {
    pub from: Vec3,
    /// To the end of the last band, at rest and in the space of the mesh.
    pub way: Vec3,
    /// Empty for a bone that belongs to no zone.
    pub zones: Vec<BodyZone>,
    pub layout: BandLayout,
}

impl BoneZones {
    pub fn at(&self, place: Vec3) -> Option<BodyZone> {
        let last = self.zones.len().checked_sub(1)?;
        let along = (place - self.from).dot(self.way) / self.way.length_squared().max(f32::MIN_POSITIVE);
        let band = match self.layout {
            BandLayout::Even | BandLayout::LegacyEven => along * self.zones.len() as f32,
            BandLayout::Cuff { fraction } => {
                let cuff = 1.0 - 2.0 * fraction;
                if along < cuff { along * 2.0 / cuff } else { 2.0 + (along - cuff) / fraction }
            }
            BandLayout::Hip { step } => {
                let across = place - (self.from + self.way * 0.5);
                let height = across.dot(step) / step.length_squared().max(f32::MIN_POSITIVE);
                let band = ((height + 2.0) as usize).min(3);
                return self.zones.get(band + if along >= 0.5 { 4 } else { 0 }).copied();
            }
        };
        self.zones.get((band as usize).min(last)).copied()
    }

    pub(super) fn is_sound(&self) -> bool {
        let layout_is_sound = match self.layout {
            BandLayout::Even | BandLayout::LegacyEven => true,
            BandLayout::Cuff { fraction } => self.zones.len() == 4 && fraction > 0.0 && fraction < 0.5,
            BandLayout::Hip { step } => self.zones.len() == 8 && step.is_finite() && step.length_squared() > 0.0,
        };
        layout_is_sound && self.from.is_finite() && self.way.is_finite() && self.zones.iter().all(|zone| BodyZones::ALL.has(*zone))
    }
}

impl Rig {
    /// A source model can be cooked again if its cached body zones use the older layout.
    pub fn has_legacy_zones(&self) -> bool {
        self.zones.first().is_some_and(|bone| bone.layout == BandLayout::LegacyEven)
    }

    /// The zone of a vertex at rest: that of the joint which holds the most of it. `None` if it belongs to none.
    pub fn zone_of(&self, influence: Influence, place: Vec3) -> Option<BodyZone> {
        let mut sums = [(0, 0, 0u32); 4];
        let mut used = 0;
        for (bone, weight) in influence.bones.into_iter().map(usize::from).zip(influence.weights).filter(|(_, weight)| *weight > 0) {
            let joint = self.bones.get(bone)?.joint;
            match sums[..used].iter_mut().find(|(known, ..)| *known == joint) {
                Some((.., sum)) => *sum += u32::from(weight),
                None => {
                    sums[used] = (joint, bone, weight.into());
                    used += 1;
                }
            }
        }
        let (_, bone, _) = sums[..used].iter().max_by_key(|(joint, _, sum)| (*sum, std::cmp::Reverse(*joint)))?;
        self.zones.get(*bone)?.at(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_zone_has_a_bit_of_its_own() {
        let mut all = BodyZones::NONE;
        for region in BodyRegion::ALL {
            let mut own = BodyZones::NONE;
            for is_left in [true, false] {
                for band in 0..region.bands() {
                    let zone = BodyZone::new(region, is_left, band);
                    assert_eq!((zone.region(), BodyZones::NONE.with(zone).single()), (region, Some(zone)));
                    own = own.with(zone);
                }
            }
            assert_eq!(own, BodyZones::of(region), "{region:?}");
            let sides = if region.has_sides() { 2 } else { 1 };
            assert_eq!(own.0.count_ones(), u32::from(region.bands()) * sides);
            assert!(all.0 & own.0 == 0 && own.are_in(BodyZones::ALL));
            all = all | own;
        }
        assert_eq!(all, BodyZones::ALL);
        assert!(all.0 & BodyZones::OTHER.0 == 0 && !BodyZones::OTHER.are_in(all) && BodyZones::OTHER.single().is_none());
        let [low, middle, high] = (all | BodyZones::OTHER).words().map(|part| part as u64);
        assert_eq!(low | middle << 24 | high << 48, (all | BodyZones::OTHER).0);
    }

    #[test]
    fn files_name_regions_and_groups_of_them() {
        for region in BodyRegion::ALL {
            assert_eq!(BodyZones::named(region.name()), Some(BodyZones::of(region)));
        }
        let of = |name| BodyZones::named(name).unwrap();
        assert_eq!(of("torso"), of("chest") | of("belly"));
        assert_eq!(of("arms"), of("upper_arms") | of("forearms"));
        assert_eq!(of("legs"), of("thighs") | of("calves"));
        assert_eq!(BodyZones::named("tail"), None);
        assert_eq!(BodyZones::named("calves.left.0"), None);
        assert_eq!(BodyZones::named("buttocks.5"), None);
        for zone in BodyZones::ALL.bands() {
            assert!(BodyZones::named(&zone.name()).unwrap().has(zone));
        }
    }

    #[test]
    fn a_bone_goes_through_its_bands() {
        let band = |band| BodyZone::new(BodyRegion::Thighs, true, band);
        let bone = BoneZones { from: Vec3::Y, way: Vec3::NEG_Y * 0.4, zones: (0..4).map(band).collect(), ..BoneZones::default() };
        for (y, expected) in [(1.3, 0), (0.95, 0), (0.85, 1), (0.65, 3), (0.1, 3)] {
            assert_eq!(bone.at(Vec3::new(0.2, y, 0.0)), Some(band(expected)), "{y}");
        }
        assert_eq!(BoneZones::default().at(Vec3::ZERO), None);
    }

    #[test]
    fn hip_and_cuff_bands_keep_their_body_distances() {
        let hips = BoneZones {
            from: Vec3::Y + Vec3::Z * 0.2,
            way: Vec3::NEG_Z * 0.4,
            zones: [BodyRegion::Hips, BodyRegion::Buttocks].into_iter()
                .flat_map(|region| (0..4).map(move |band| BodyZone::new(region, true, band))).collect(),
            layout: BandLayout::Hip { step: Vec3::Y * 0.04 },
        };
        for (y, band) in [(0.94, 0), (0.98, 1), (1.02, 2), (1.06, 3)] {
            assert_eq!(hips.at(Vec3::new(0.1, y, 0.1)), Some(BodyZone::new(BodyRegion::Hips, true, band)));
            assert_eq!(hips.at(Vec3::new(0.1, y, -0.1)), Some(BodyZone::new(BodyRegion::Buttocks, true, band)));
        }
        let cuff = BoneZones {
            from: Vec3::Y * 0.5,
            way: Vec3::NEG_Y * 0.4,
            zones: (0..4).map(|band| BodyZone::new(BodyRegion::Calves, true, band)).collect(),
            layout: BandLayout::Cuff { fraction: 0.04 / 0.4 },
        };
        for (y, band) in [(0.20, 1), (0.179, 2), (0.141, 2), (0.139, 3), (0.101, 3)] {
            assert_eq!(cuff.at(Vec3::new(0.1, y, 0.0)), Some(BodyZone::new(BodyRegion::Calves, true, band)));
        }
    }
}
