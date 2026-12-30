//! Up to eight boxes that hold a mesh closer than the one around all of it. A string of lights hangs across a street, and the box around
//! it is mostly air. When it swings, the pages of shadows below the air don't have to be drawn again.
//!
//! They stand in the place of the children of a node, right below the nodes of the mesh, and `child` of the first says how many there are.
use super::*;
use glam::Vec3;

/// A bit of [`GpuMesh::flags`] that is free there, for a mesh that has them.
pub(crate) const PRESENT: u32 = 1 << 14;
const MOST: usize = 8;
/// Where a part may be cut in two, along its longest side.
const CUTS: usize = 16;

#[derive(Clone, Copy)]
struct Room {
    lo: Vec3,
    hi: Vec3,
}

impl Room {
    const EMPTY: Self = Self { lo: Vec3::INFINITY, hi: Vec3::NEG_INFINITY };

    fn with(self, other: Self) -> Self {
        Self { lo: self.lo.min(other.lo), hi: self.hi.max(other.hi) }
    }
    /// Half of the surface. An empty one has none.
    fn area(self) -> f32 {
        let side = (self.hi - self.lo).max(Vec3::ZERO);
        side.x * side.y + side.y * side.z + side.z * side.x
    }
}

struct Part {
    rooms: Vec<Room>,
    around: Room,
}

impl Part {
    fn of(rooms: Vec<Room>) -> Self {
        let around = rooms.iter().fold(Room::EMPTY, |all, room| all.with(*room));
        Self { rooms, around }
    }

    /// The two halves with the smallest surface in all, if that is any smaller than now.
    fn cut(&self) -> Option<[Self; 2]> {
        let side = self.around.hi - self.around.lo;
        let axis = side.max_position();
        let bin_of = |room: &Room| {
            let along = ((room.lo + room.hi) * 0.5 - self.around.lo)[axis] / side[axis];
            ((along * CUTS as f32) as usize).min(CUTS - 1)
        };
        let mut bins = [Room::EMPTY; CUTS];
        for room in &self.rooms {
            let bin = &mut bins[bin_of(room)];
            *bin = bin.with(*room);
        }
        let area = |bins: &[Room]| bins.iter().fold(Room::EMPTY, |all, bin| all.with(*bin)).area();
        let cost = |cut: &usize| area(&bins[..*cut]) + area(&bins[*cut..]);
        let cut = (1..CUTS).min_by(|a, b| cost(a).total_cmp(&cost(b)))?;
        if cost(&cut) >= self.around.area() {
            return None;
        }
        let (low, high): (Vec<_>, Vec<_>) = self.rooms.iter().partition(|room| bin_of(room) < cut);
        (!low.is_empty() && !high.is_empty()).then(|| [Self::of(low), Self::of(high)])
    }
}

/// The boxes of a mesh, or none if they aren't much closer than the box around all of it. What sways or has bones gets none, because it
/// leaves them.
///
/// They hold the finest level. A coarser one is off from it by less than a page shows, and the shadows look that much beside the boxes.
pub(crate) fn of(flags: u32, clusters: &[GpuClusterHeader]) -> Option<GpuBvhNode> {
    if flags & (CLUSTER_SWAYS | CLUSTER_BONES) != 0 {
        return None;
    }
    let finest = clusters.iter().filter(|cluster| cluster.child_page == NONE);
    let rooms: Vec<_> = finest
        .map(|cluster| {
            let (center, half) = (Vec3::from(cluster.cull_center), Vec3::from(cluster.half_extent));
            Room { lo: center - half, hi: center + half }
        })
        .collect();
    let whole = Part::of(rooms);
    let around = whole.around.area();
    if whole.rooms.len() < 2 || !around.is_finite() {
        return None;
    }
    let mut parts = vec![whole];
    while parts.len() < MOST {
        // The largest one that can be cut.
        parts.sort_by(|a, b| b.around.area().total_cmp(&a.around.area()));
        let Some((at, halves)) = parts.iter().enumerate().find_map(|(at, part)| Some((at, part.cut()?))) else { break };
        parts.swap_remove(at);
        parts.extend(halves);
    }
    if parts.iter().map(|part| part.around.area()).sum::<f32>() > 0.5 * around {
        return None;
    }
    let mut node = GpuBvhNode { children: [GpuBvhChild { child: NONE, ..Zeroable::zeroed() }; MOST] };
    for (child, Part { around, .. }) in node.children.iter_mut().zip(&parts) {
        let center = (around.lo + around.hi) * 0.5;
        let half = (around.hi - center).max(center - around.lo) + center.abs() * f32::EPSILON + 1.0e-5;
        *child = GpuBvhChild { center: center.into(), half_extent: half.into(), child: parts.len() as u32, ..Zeroable::zeroed() };
    }
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cluster(center: Vec3, half: Vec3) -> GpuClusterHeader {
        GpuClusterHeader { cull_center: center.into(), half_extent: half.into(), child_page: NONE, ..Zeroable::zeroed() }
    }

    #[test]
    fn a_cable_across_a_street_gets_boxes_and_a_crate_gets_none() {
        let cable: Vec<_> = (0..40).map(|i| cluster(Vec3::new(0.2, -0.01 * i as f32, 0.15) * i as f32, Vec3::splat(0.12))).collect();
        let node = of(0, &cable).expect("a cable has parts");
        let count = node.children[0].child as usize;
        assert!((4..=MOST).contains(&count), "{count}");
        for cluster in &cable {
            let (center, half) = (Vec3::from(cluster.cull_center), Vec3::from(cluster.half_extent));
            let holds = |child: &GpuBvhChild| {
                ((center - Vec3::from(child.center)).abs() + half).cmple(Vec3::from(child.half_extent)).all()
            };
            assert!(node.children[..count].iter().any(holds), "{center} is in none of them");
        }
        assert!(node.children[count..].iter().all(|child| child.child == NONE));

        let mut solid = vec![];
        for i in 0..27 {
            solid.push(cluster(Vec3::new((i % 3) as f32, (i / 3 % 3) as f32, (i / 9) as f32), Vec3::splat(0.5)));
        }
        assert!(of(0, &solid).is_none(), "a crate fills its box");
        assert!(of(CLUSTER_SWAYS, &cable).is_none() && of(CLUSTER_BONES, &cable).is_none(), "those leave their boxes");
        assert!(of(0, &cable[..1]).is_none() && of(0, &[]).is_none());
        // Coarser levels say nothing.
        cable.iter().for_each(|c| solid.push(GpuClusterHeader { child_page: 0, ..*c }));
        assert!(of(0, &solid).is_none());
    }
}
