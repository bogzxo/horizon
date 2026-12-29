use super::super::{CELL, Detail, Node, Site, World};
use super::{Land, Rock};
use glam::Vec2;

use crate::terrain::{Area, Part, on_cell};

fn step(detail: Detail) -> f32 {
    match detail {
        Detail::Trees => 2.0,
        Detail::Groups | Detail::Canopy | Detail::Crowns(_) => CELL / 16.0,
    }
}

// Match the coarse edge on both sides even while a neighboring cell changes LOD.
fn vertex(p: Vec2, detail: Detail, height: &impl Fn(Vec2) -> f32) -> f32 {
    if detail == Detail::Trees {
        let coarse = step(Detail::Groups);
        let (axis, offset) = if p.x % CELL == 0.0 {
            (Vec2::Y, p.y.rem_euclid(coarse))
        } else if p.y % CELL == 0.0 {
            (Vec2::X, p.x.rem_euclid(coarse))
        } else {
            return height(p);
        };
        if offset != 0.0 {
            let start = p - axis * offset;
            let a = height(start);
            return a + (height(start + axis * coarse) - a) * (offset / coarse);
        }
    }
    height(p)
}

// Cap the grid at 64 intervals as on a near tile. Sample the divide
// before cooking a dry tile, so a level-three node cannot lose a narrow
// crest between two 64 m rows. Each refinement retains all habitat sites.
fn canopy_step(key: Node, shore: bool, height: &impl Fn(Vec2) -> f32) -> f32 {
    let width = key.size();
    if shore {
        return (width / 64.0).max(CELL / 16.0);
    }
    if key.level >= 2 {
        let step = width / 4.0;
        for z in 0..=4 {
            for x in 0..=4 {
                if height(key.min() + Vec2::new(x as f32, z as f32) * step) > 285.0 {
                    return (width / 64.0).max(16.0);
                }
            }
        }
    }
    width / 16.0
}

fn edited_vertex(p: Vec2, detail: Detail, height: &impl Fn(Vec2) -> f32, edits: &super::super::edits::Snapshot) -> f32 {
    let coarse = vertex(p, detail, &|q| height(q) + edits.sample(q).height);
    if detail == Detail::Trees && ((p.x % CELL == 0.0 && p.y % 8.0 != 0.0) || (p.y % CELL == 0.0 && p.x % 8.0 != 0.0)) {
        // Here vertex() interpolated two anchors and did not sample p.
        return coarse + edits.sample(p).height;
    }
    coarse
}

pub(super) fn streamed_grid(
    key: Node,
    detail: Detail,
    world: &World,
    edits: &super::super::edits::Snapshot,
) -> (Part, Vec<(Site, Rock)>) {
    let detail = if detail != Detail::Trees && edits.fine_edge(key) { Detail::Trees } else { detail };
    let cell = if detail == Detail::Canopy && key.level > 0 {
        canopy_step(key, world.network.mask(key) != 0, &|p| world.height(p))
    } else {
        step(detail)
    };
    let lo = key.min();
    let hi = lo + Vec2::splat(key.size());
    let min = (lo / cell).as_ivec2();
    let area = Area::new(min, min + glam::IVec2::splat((key.size() / cell) as i32 + 1));
    // Keep the visible samples in row order for paint and roots. The
    // gradient that selects a ledge then costs no extra hillside samples.
    let mut sites = Vec::with_capacity(area.count());
    let part = Part::sample(area, cell, |p| {
        if p.cmplt(lo).any() || p.cmpgt(hi).any() {
            return edited_vertex(p, detail, &|q| world.height(q), edits);
        }
        let (mut site, mut rock) = world.sample_rock(p);
        if rock.strength > 0.0 && cell > 8.0 {
            // Filter the step and its shading together as a grid interval
            // grows from one fifth of a formation to half of one.
            let keep = 1.0 - super::smooth(38.4, 96.0, cell * site.slope.length());
            site.height = rock.bed + keep * (site.height - rock.bed);
            rock.strength *= keep;
            rock.talus *= keep;
        }
        sites.push((site, rock));
        edited_vertex(p, detail, &|q| if p == q { site.height } else { world.height(q) }, edits)
    });
    (part, sites)
}

#[cfg(test)]
pub(in crate::scene3d::streaming) fn grid(key: Node, detail: Detail, height: impl Fn(Vec2) -> f32) -> Part {
    let cell = if detail == Detail::Canopy { key.size() / 16.0 } else { step(detail) };
    let min = (key.min() / cell).as_ivec2();
    let area = Area::new(min, min + glam::IVec2::splat((key.size() / cell) as i32 + 1));
    Part::sample(area, cell, |p| vertex(p, detail, &height))
}

impl Land {
    pub(in crate::scene3d::streaming) fn edited_surface(
        &self,
        p: Vec2,
        detail: Detail,
        height: impl Fn(Vec2) -> f32,
        edits: &super::super::edits::Snapshot,
    ) -> (f32, Vec2) {
        let key = (p / CELL).floor().as_ivec2();
        let detail =
            if detail != Detail::Trees && edits.fine_edge(Node { x: key.x, z: key.y, level: 0 }) { Detail::Trees } else { detail };
        let step = step(detail);
        let base = (p / step).floor() * step;
        let corners =
            [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE].map(|offset| edited_vertex(base + offset * step, detail, &height, edits));
        let (y, slope) = on_cell(corners, (p - base) / step);
        (y, slope / step)
    }

    /// Height and gradient on the rendered triangle in a 128 m leaf cell.
    pub fn surface(&self, p: Vec2, detail: Detail, height: impl Fn(Vec2) -> f32) -> (f32, Vec2) {
        let step = step(detail);
        let base = (p / step).floor() * step;
        let f = (p - base) / step;
        let corners = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE].map(|offset| vertex(base + offset * step, detail, &height));
        let (y, slope) = on_cell(corners, f);
        (y, slope / step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_ridges_keep_their_crest_and_all_habitat_samples() {
        for level in 1..=4 {
            let key = Node { x: -8, z: 0, level };
            let centre = key.min() + Vec2::splat(key.size() * 0.5);
            let ridge = |p: Vec2| 360.0 - (p - centre).length();
            let fine = canopy_step(key, false, &ridge);
            let coarse = canopy_step(key, false, &|_| 10.0);
            assert_eq!(fine, (key.size() / 64.0).max(16.0));
            assert_eq!(coarse, key.size() / 16.0);
            assert_eq!(coarse % fine, 0.0);
            assert!(canopy_step(key, true, &ridge) <= fine);
        }
    }

    #[test]
    fn roots_follow_both_triangles_and_the_carved_bed() {
        let land = Land::new(112, 4831);
        let height = |p: Vec2| land.height(p) - 5.0 * (1.0 - p.x.abs() / 30.0).max(0.0);
        let key = Node { x: -1, z: -2, level: 0 };
        for detail in [Detail::Trees, Detail::Groups, Detail::Canopy] {
            let part = grid(key, detail, height);
            let surface = part.surface();
            for triangle in surface.triangles {
                let [a, b, c] = triangle.map(|index| surface.positions[index as usize]);
                let center = (a + b + c) / 3.0;
                let p = Vec2::new(center.x, center.z);
                let (y, grad) = land.surface(p, detail, height);
                assert!((y - center.y).abs() < 0.0001);
                assert_eq!(part.surface_at(p), Some((y, grad)));
            }
        }
    }

    #[test]
    fn canopy_edges_share_the_group_grid_and_skirts_bridge_larger_nodes() {
        let land = Land::new(112, 4831);
        let height = |p| land.height(p);
        for level in [0, 1] {
            let key = Node { x: 0, z: -2, level };
            let canopy = grid(key, Detail::Canopy, height);
            let mesh = crate::assets3d::ground::mesh_of(&canopy);
            let side = canopy.area().size().x as usize;
            assert_eq!(side, 17);
            for z in 0..1 << level {
                let group = grid(Node { x: -1, z: key.z + z, level: 0 }, Detail::Groups, height);
                for i in 0..=16 {
                    let p = key.min() + Vec2::Y * (CELL * z as f32 + i as f32 * group.cell());
                    let a = group.surface_at(p).unwrap().0;
                    let b = canopy.surface_at(p).unwrap().0;
                    if level == 0 || i % 2 == 0 {
                        assert!((a - b).abs() < 0.0001);
                    } else {
                        let row = (z as usize * 16 + i) / 2;
                        let top = mesh.positions[row * side];
                        let bottom = mesh.positions[side * side + row];
                        assert!(top.y - bottom.y > (a - b).abs());
                    }
                }
            }
        }
    }

    #[test]
    fn adjacent_lods_match_on_both_axes() {
        for seed in [0, 73, 4831, u32::MAX] {
            let land = Land::new(352, seed);
            for axis in [Vec2::X, Vec2::Y] {
                for i in -256..=256 {
                    let p = axis * i as f32 - axis.perp() * CELL;
                    let at = |detail| land.surface(p, detail, |q| land.height(q)).0;
                    assert!((at(Detail::Trees) - at(Detail::Groups)).abs() < 0.0001);
                }
            }
        }
    }
}
