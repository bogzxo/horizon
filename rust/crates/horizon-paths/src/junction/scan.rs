use std::collections::BTreeMap;

use glam::{Vec2, Vec3Swizzles};
use rstar::{AABB, RTree, RTreeObject};

use super::{Crossing, Mouth, RoadEdge, middle};

#[derive(Clone, Copy)]
struct Segment {
    road: usize,
    start: usize,
    end: usize,
    from: Vec2,
    along: Vec2,
    envelope: AABB<[f32; 2]>,
}

impl RTreeObject for Segment {
    type Envelope = AABB<[f32; 2]>;
    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

impl Segment {
    fn new(road: usize, start: usize, end: usize, edges: &[RoadEdge]) -> Option<Self> {
        let from = middle(edges[start]).xz();
        let to = middle(edges[end]).xz();
        let along = to - from;
        if along.length_squared() <= 1e-8 {
            return None;
        }
        Some(Self {
            road,
            start,
            end,
            from,
            along,
            envelope: AABB::from_corners((from.min(to) - 0.001).to_array(), (from.max(to) + 0.001).to_array()),
        })
    }

    fn mouth(self, edges: &[RoadEdge], t: f32) -> Mouth {
        let at = self.from + self.along * t;
        let next = self.start + 1 + edges[self.start + 1..self.end].partition_point(|edge| {
            (middle(*edge).xz() - at).dot(self.along) < 0.0
        });
        let [a, b] = [edges[next - 1], edges[next]];
        let along = middle(b).xz() - middle(a).xz();
        let t = ((at - middle(a).xz()).dot(along) / along.length_squared()).clamp(0.0, 1.0);
        let half_width = |e: RoadEdge| (e.left - e.right).length() * 0.5;
        Mouth {
            road: self.road,
            distance: a.distance + (b.distance - a.distance) * t,
            half_width: half_width(a) + (half_width(b) - half_width(a)) * t,
            tangent: along.normalize_or_zero(),
            segment: next - 1,
            fraction: t,
        }
    }
}

fn segments_of(road: usize, edges: &[RoadEdge], into: &mut Vec<Segment>) {
    let mut start = 0;
    while start + 1 < edges.len() {
        let mut end = start + 1;
        let from = middle(edges[start]).xz();
        let mut to = middle(edges[end]).xz();
        if let Some(along) = (to - from).try_normalize() {
            // Authored straight sections can have hundreds of samples for grade and terrain.
            // Index them together and recover the exact sample when an intersection is found.
            while let Some(edge) = edges.get(end + 1) {
                let next = middle(*edge).xz();
                if (next - to).dot(along) <= 0.0 || (next - from).perp_dot(along).abs() > 0.0005 {
                    break;
                }
                to = next;
                end += 1;
            }
        }
        if let Some(segment) = Segment::new(road, start, end, edges) {
            into.push(segment);
        }
        start = end;
    }
}

/// Detect intersections and endpoints that reach another strip. The tree indexes the line
/// segments, so the cost depends on intersections rather than all road pairs.
pub fn crossings(roads: &[Vec<RoadEdge>]) -> Vec<Crossing> {
    let mut segments = Vec::new();
    for (road, edges) in roads.iter().enumerate() {
        segments_of(road, edges, &mut segments);
    }
    let tree = RTree::bulk_load(segments.clone());
    let mut pairs = BTreeMap::<(usize, usize), Vec<Crossing>>::new();
    for a in segments {
        for &b in tree
            .locate_in_envelope_intersecting(a.envelope)
            .filter(|b| b.road > a.road)
        {
            let det = a.along.perp_dot(b.along);
            if det.abs() <= 1e-6 {
                continue;
            }
            let delta = b.from - a.from;
            let t = delta.perp_dot(b.along) / det;
            let s = delta.perp_dot(a.along) / det;
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&s) {
                add(
                    &mut pairs,
                    roads,
                    a.from + t * a.along,
                    a.mouth(&roads[a.road], t),
                    b.mouth(&roads[b.road], s),
                );
            }
        }
    }
    let reach = roads
        .iter()
        .flatten()
        .map(|edge| (edge.right - edge.left).length_squared())
        .fold(0.01_f32, f32::max)
        .sqrt() * 0.5;
    for (road, edges) in roads.iter().enumerate() {
        if edges.len() < 2 || super::closed(edges) {
            continue;
        }
        let last = edges.len() - 2;
        for (index, t) in [(0, 0.0), (last, 1.0)] {
            let Some(segment) = Segment::new(road, index, index + 1, edges) else {
                continue;
            };
            let at = segment.from + t * segment.along;
            let envelope = AABB::from_corners((at - reach).to_array(), (at + reach).to_array());
            let mut nearest = BTreeMap::<usize, (f32, Vec2, Mouth)>::new();
            for &other in tree
                .locate_in_envelope_intersecting(envelope)
                .filter(|other| other.road != road)
            {
                let t = ((at - other.from).dot(other.along) / other.along.length_squared())
                    .clamp(0.0, 1.0);
                let point = other.from + t * other.along;
                let squared = at.distance_squared(point);
                let mouth = other.mouth(&roads[other.road], t);
                if squared <= mouth.half_width * mouth.half_width
                    && nearest.get(&other.road).is_none_or(|(best, _, old)| {
                        (squared, mouth.segment) < (*best, old.segment)
                    })
                {
                    nearest.insert(other.road, (squared, point, mouth));
                }
            }
            for (_, (_, point, mouth)) in nearest {
                add(&mut pairs, roads, point, segment.mouth(edges, t), mouth);
            }
        }
    }
    pairs.into_values().flatten().collect()
}

fn add(
    pairs: &mut BTreeMap<(usize, usize), Vec<Crossing>>,
    roads: &[Vec<RoadEdge>],
    at: Vec2,
    mut a: Mouth,
    mut b: Mouth,
) {
    if a.road > b.road {
        std::mem::swap(&mut a, &mut b);
    }
    if continuing(roads, &a, &b) {
        return;
    }
    let reach = a.half_width.min(b.half_width).max(0.05);
    let pair = pairs.entry((a.road, b.road)).or_default();
    // Intersections can be found on both segments of a shared station. Use a stable choice.
    if let Some(old) = pair
        .iter_mut()
        .find(|old| old.at.distance_squared(at) <= reach * reach)
    {
        if (a.segment, b.segment) < (old.mouths[0].segment, old.mouths[1].segment) {
            *old = Crossing { at, mouths: [a, b] };
        }
    } else {
        pair.push(Crossing { at, mouths: [a, b] });
    }
}

fn continuing(roads: &[Vec<RoadEdge>], a: &Mouth, b: &Mouth) -> bool {
    let end = |mouth: &Mouth| {
        let road = &roads[mouth.road];
        if super::closed(road) {
            return None;
        }
        let last = road.last()?;
        if mouth.distance <= 0.1 {
            Some((middle(road[0]).xz(), mouth.tangent))
        } else if last.distance - mouth.distance <= 0.1 {
            Some((middle(*last).xz(), -mouth.tangent))
        } else {
            None
        }
    };
    end(a).zip(end(b)).is_some_and(|((a, into), (b, away))| {
        a.distance_squared(b) <= 0.1 * 0.1 && into.dot(away) < -20.0_f32.to_radians().cos()
    })
}
