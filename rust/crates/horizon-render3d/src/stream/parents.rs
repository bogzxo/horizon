//! Motion intervals for the camera hierarchy. The extra records precede
//! the regular nodes in reverse order, so their addresses depend only on
//! bvh_base. No cooked data, shadow bounds or LOD spheres change.
use super::*;
use glam::Vec3;

// Bits 16..25 hold motion scales. Bit 15 is free in the GPU mesh record.
pub(super) const PRESENT: u32 = 1 << 15;

#[derive(Clone, Copy)]
struct Span {
    half: [f32; 3],
    weights: u32,
    code: u8,
}

impl Span {
    fn of(c: &GpuClusterHeader, ready: bool) -> Self {
        let half = c.half_extent;
        if c.layout_bits & CLUSTER_SWAYS == 0 {
            return Self { half, weights: 0, code: 1 };
        }
        if ready && c.counts[3] != 0 {
            return Self { half, weights: c.group, code: c.counts[3] };
        }
        // A page that has yet to arrive can have any legal weight or step.
        Self { half, weights: (1 << 27) - 128, code: 129 }
    }
}

pub(super) struct Parents {
    spans: Vec<Span>,
    seen: Vec<bool>,
    table: Vec<GpuBvhNode>,
    dirty: bool,
}

impl Parents {
    pub(super) fn new(headers: &[GpuClusterHeader], shared: u32, pages: usize, nodes: usize) -> Self {
        Self {
            spans: headers.iter().map(|c| Span::of(c, c.page == shared)).collect(),
            seen: vec![false; pages],
            table: vec![GpuBvhNode::zeroed(); nodes + 1],
            dirty: true,
        }
    }

    pub(super) fn add(&mut self, page: usize, first: usize, packed: &[GpuClusterHeader]) {
        if std::mem::replace(&mut self.seen[page], true) { return; }
        for (span, c) in self.spans[first..].iter_mut().zip(packed) {
            *span = Span::of(c, true);
        }
        self.dirty = true;
    }

    pub(super) fn refresh(&mut self, gpu: &Gpu, scene: &SceneResources, asset: &dyn MeshAsset, start: u32) {
        if self.dirty {
            self.build(asset.bvh(), asset.clusters());
            write_items(gpu, &scene.bvh_nodes, start, &self.table);
            self.dirty = false;
        }
    }

    pub(super) fn build(&mut self, nodes: &[GpuBvhNode], headers: &[GpuClusterHeader]) {
        let root = self.reduce(nodes, headers, 0);
        self.table[nodes.len()].children[0] = root;
    }

    // Each child stores the unbent box, the four weight extrema in child,
    // and the low and high grid step codes in lod_sphere.x and max_parent_error.
    fn reduce(&mut self, nodes: &[GpuBvhNode], headers: &[GpuClusterHeader], id: usize) -> GpuBvhChild {
        let mut total = Union::empty();
        for (k, node) in nodes[id].children.iter().enumerate() {
            if node.child == NONE { continue; }
            let child = if node.child >> 31 == 0 {
                self.reduce(nodes, headers, node.child as usize)
            } else {
                let first = (node.child & 0x3ffffff) as usize;
                let end = first + ((node.child >> 26 & 31) + 1) as usize;
                let mut leaf = Union::empty();
                for (c, span) in headers[first..end].iter().zip(&self.spans[first..end]) {
                    leaf.add(c.cull_center, span.half, span.weights, span.code as f32, span.code as f32);
                }
                leaf.finish()
            };
            self.table[nodes.len() - 1 - id].children[k] = child;
            total.add(child.center, child.half_extent, child.child, child.lod_sphere[0], child.max_parent_error);
        }
        total.finish()
    }

    #[cfg(test)]
    pub(super) fn at(&self, index: usize, number: usize) -> GpuBvhChild {
        self.table[self.table.len() - 1 - index].children[number]
    }
}

struct Union {
    lo: Vec3,
    hi: Vec3,
    weights: u32,
    low: f32,
    high: f32,
}

impl Union {
    fn empty() -> Self {
        Self { lo: Vec3::splat(f32::MAX), hi: Vec3::splat(f32::MIN), weights: 127, low: 129., high: 1. }
    }

    fn add(&mut self, center: [f32; 3], half: [f32; 3], weights: u32, low: f32, high: f32) {
        let (p, h) = (Vec3::from(center), Vec3::from(half));
        self.lo = self.lo.min(p - h);
        self.hi = self.hi.max(p + h);
        self.low = self.low.min(low);
        self.high = self.high.max(high);
        let highest = |mask: u32| (self.weights & mask).max(weights & mask);
        self.weights = (self.weights & 127).min(weights & 127)
            | highest(127 << 7) | highest(127 << 14) | highest(63 << 21);
    }

    fn finish(self) -> GpuBvhChild {
        let mid = (self.hi + self.lo) * 0.5;
        let half = (self.hi - mid).max(mid - self.lo) + mid.abs() * f32::EPSILON + 0.00001;
        GpuBvhChild {
            center: mid.into(), half_extent: half.into(), child: self.weights,
            lod_sphere: [self.low, 0., 0., 0.], max_parent_error: self.high,
        }
    }
}
