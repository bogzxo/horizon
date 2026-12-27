//! What the memory of the graphics card holds, by owner.

use std::collections::BTreeMap;
use std::fmt;

/// The owners, with words that the labels of their buffers and textures start with. The first that fits counts.
/// A label that is on no list shows up under "other" with its name.
const OWNERS: [(&str, &[&str]); 12] = [
    ("textures", &["sRGB maps", "linear maps", "normal maps", "no maps", "maps that"]),
    ("geometry", &["geometry heap", "stream", "meshes", "cluster headers", "BVH nodes", "page table", "page requests"]),
    (
        "culling",
        &["work queue", "cluster queue", "visible clusters", "raster list", "counters", "node args", "HZB", "nearest depths"],
    ),
    (
        "picture",
        &[
            "visibility", "depth", "G-buffer", "HDR", "motion", "occlusion", "bloom", "last picture", "3D layer", "TAA", "GTAO",
            "indirect light", "reflections", "software", "lights that reach a pixel", "surfaces of a frame", "kept light", "no kept light", "light kinds", "light masks", "lamps in a tile",
        ],
    ),
    ("instances", &["instance", "materials", "lights", "light slots"]),
    (
        "shadows",
        &["shadow", "lists of clusters in shadow", "clusters in shadow", "moved boxes", "groups of casters", "frames of the last moves", "sway fields"],
    ),
    ("light probes", &["light of the probes", "light probe", "reflection", "cube face", "places of the probes", "what the probes see", "gather", "answers"]),
    ("sky and fog", &["sky", "fog", "froxel", "atmosphere", "BRDF"]),
    ("grass", &["grass", "land with grass", "colours under grass", "bundles of grass", "ground under grass", "corners of grass", "what grass stands on", "tracks on the ground"]),
    ("particles", &["particles", "puffs of smoke"]),
    ("glass", &["glass", "pane", "no glass", "behind the glass", "around the glass", "nearest pane"]),
    ("on its way", &["(wgpu internal)", "read back", "picks"]),
];

/// The memory that wgpu took from the driver. What the driver keeps for itself isn't in it, like pipelines and the
/// pictures of a window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardMemory {
    /// All blocks together, with what is free in them.
    pub reserved: u64,
    /// The largest first.
    pub owners: Vec<MemoryOwner>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryOwner {
    pub name: &'static str,
    pub bytes: u64,
    /// Label, how many there are, and their bytes together. The largest first.
    pub parts: Vec<(String, u32, u64)>,
}

impl CardMemory {
    /// `None` on a device that doesn't tell, such as a browser's. Asks for every allocation, so not for every frame.
    pub fn of(device: &wgpu::Device) -> Option<Self> {
        let report = device.generate_allocator_report()?;
        let parts = report.allocations.iter().map(|part| (part.name.as_str(), part.size));
        Some(Self::new(report.total_reserved_bytes, parts))
    }

    fn new<'a>(reserved: u64, allocations: impl Iterator<Item = (&'a str, u64)>) -> Self {
        let mut labels: BTreeMap<&str, (u32, u64)> = BTreeMap::new();
        for (label, bytes) in allocations {
            let (count, sum) = labels.entry(label).or_default();
            *count += 1;
            *sum += bytes;
        }
        let mut owners: BTreeMap<&str, MemoryOwner> = BTreeMap::new();
        for (label, (count, bytes)) in labels {
            let of = |(_, starts): &&(&str, &[&str])| starts.iter().any(|start| label.starts_with(start));
            let name = OWNERS.iter().find(of).map_or("other", |(name, _)| *name);
            let owner = owners.entry(name).or_insert_with(|| MemoryOwner { name, ..MemoryOwner::default() });
            owner.bytes += bytes;
            owner.parts.push((label.into(), count, bytes));
        }
        let mut owners: Vec<MemoryOwner> = owners.into_values().collect();
        owners.sort_by_key(|owner| std::cmp::Reverse(owner.bytes));
        owners.iter_mut().for_each(|owner| owner.parts.sort_by_key(|(_, _, bytes)| std::cmp::Reverse(*bytes)));
        Self { reserved, owners }
    }

    pub fn used(&self) -> u64 {
        self.owners.iter().map(|owner| owner.bytes).sum()
    }
}

/// A line for each owner with its largest parts.
impl fmt::Display for CardMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mb = |bytes: u64| bytes as f64 / 1e6;
        writeln!(f, "Card memory: {:.0} MB in use of {:.0} MB taken", mb(self.used()), mb(self.reserved))?;
        for owner in &self.owners {
            write!(f, "{:>8.1} MB {}:", mb(owner.bytes), owner.name)?;
            for (label, count, bytes) in owner.parts.iter().take(6) {
                let times = if *count > 1 { format!(" ({count} times)") } else { String::new() };
                write!(f, " {label}{times} {:.1},", mb(*bytes))?;
            }
            let (left, rest) = owner.parts.iter().skip(6).fold((0, 0), |(n, sum), part| (n + 1, sum + part.2));
            writeln!(f, " {left} more {:.1}", mb(rest))?;
        }
        // On DirectX 12 the driver keeps what is recorded in main memory, and nobody tells how much that is.
        let hold = horizon_graphics::made::encoders_that_hold();
        if hold > 0 {
            writeln!(f, "{hold:>8} command encoders hold memory that isn't counted here")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_has_one_owner() {
        let parts = [("geometry heap", 500), ("shadow atlas", 80), ("shadow views", 5), ("new thing", 7), ("depth", 1)];
        let twice = parts.iter().chain(&parts[..1]).copied();
        let memory = CardMemory::new(1000, twice);
        let owners: Vec<_> = memory.owners.iter().map(|owner| (owner.name, owner.bytes)).collect();
        assert_eq!(owners, [("geometry", 1000), ("shadows", 85), ("other", 7), ("picture", 1)]);
        assert_eq!((memory.used(), &memory.owners[0].parts[0]), (1093, &("geometry heap".into(), 2, 1000)));
        assert!(memory.to_string().contains("new thing"));
        let owner = |label: &str| CardMemory::new(0, [(label, 1)].into_iter()).owners[0].name;
        assert_eq!(owner("TAA history"), "picture");
        assert_eq!(owner("lights that reach a pixel"), "picture");
        assert_eq!(owner("reflections"), "picture");
        assert_eq!(owner("reflection boxes"), "light probes");
        assert_eq!(owner("lights of all views"), "instances");
        assert_eq!(owner("clusters in shadow pages"), "shadows");
    }
}
