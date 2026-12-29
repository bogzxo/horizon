//! Resolve removals against the untouched scatter, then place additions.
//! Never run a random draw or change the occupancy test because of a removal.
use super::*;
use edits::{Gone, Reason};
use std::collections::BTreeSet;

pub(super) struct Changes {
    pub snapshot: Snapshot,
    pub paint: bool,
    removed: BTreeSet<PlantId>,
    stands: BTreeSet<(i32, i32, u64)>,
}

impl Changes {
    pub fn removed(&self, id: PlantId) -> bool {
        self.removed.contains(&id)
    }
    pub fn edited_stand(&self, key: Node, number: u64) -> bool {
        self.stands.contains(&(key.x, key.z, number))
    }

    pub fn surface(&self, world: &World, p: Vec2, detail: Detail) -> (f32, Vec2) {
        if !self.paint {
            return world.surface(p, detail);
        }
        world.land.edited_surface(p, detail, |q| world.height(q), &self.snapshot)
    }

    pub fn floor(&self, out: &mut Vec<Placement>, records: &mut Plants, colonies: Vec<(std::ops::Range<usize>, PlantId)>) {
        let mut write = colonies.first().map_or(out.len(), |a| a.0.start);
        for (range, id) in colonies {
            if self.removed(id) {
                continue;
            }
            for i in range {
                records.cover(id, &out[i]);
                if i != write {
                    out.swap(i, write);
                }
                write += 1;
            }
        }
        out.truncate(write);
    }
}

impl Terrain {
    // Traverse the segment in half-cell steps and test adjacent owners too.
    // A stand can put a member up to 15 m beyond its home cell. The
    // horizontal reject avoids sampling relief for almost every tree.
    pub(super) fn trunk_ray(&self, active: &ground::ActiveGround, from: Vec3, dir: Vec3, mut limit: f32) -> Option<(f32, Vec3)> {
        use glam::Vec3Swizzles;
        use obstacles::{Solid, box_hit};
        let extent = self.biome.side as f32 * CELL * 0.5 + 20.0;
        let hi = Vec3::new(extent, f32::INFINITY, extent);
        let first = box_hit(-hi, hi, from, dir, limit)?;
        let speed = dir.xz().length();
        let length = ((limit - first) * speed).min(3.0 * extent);
        let steps = if speed == 0.0 { 0 } else { (length / (CELL * 0.5)).ceil() as usize };
        let mut best = None;
        let mut seen = BTreeSet::new();
        for i in 0..=steps {
            let t = if i == 0 { first } else { first + length * (i as f32 / steps as f32) / speed };
            if t > limit + CELL / speed {
                break;
            }
            let at = ((from.xz() + dir.xz() * t) / CELL).floor().as_ivec2();
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let key = Node { x: at.x + dx, z: at.y + dz, level: 0 };
                    if !self.in_world([key.x, key.z]) || !seen.insert(key) || active.detailed(key) {
                        continue;
                    }
                    let low = key.min();
                    let lo = Vec3::new(low.x - 20.0, f32::NEG_INFINITY, low.y - 20.0);
                    let hi = Vec3::new(low.x + CELL + 20.0, f32::INFINITY, low.y + CELL + 20.0);
                    if box_hit(lo, hi, from, dir, limit).is_none() {
                        continue;
                    }
                    let edits = self.changes(key, self.edits.as_ref().map(|e| e.snapshot(key)).unwrap_or_default());
                    let mut test = |solid: Solid| {
                        if let Some(hit) = solid.cast(from, dir, limit) {
                            limit = hit.0;
                            best = Some(hit);
                        }
                    };
                    if let Some(d) = edits.snapshot.cell(key) {
                        for (id, a) in &d.added {
                            if id.layer == Layer::Tree
                                && let Some(index) = self.biome.names.iter().position(|n| *n == a.model)
                                && let Some(crown) = self.crown(index)
                            {
                                test(Solid::trunk(Vec3::from(a.position), a.scale, crown));
                            }
                        }
                    }
                    let entry = self.stands(key);
                    for (number, stand) in entry.get().unwrap().groups.iter().enumerate() {
                        let turn = Mat3::from_rotation_y(stand.yaw) * stand.scale;
                        for (i, m) in self.biome.groups[stand.group].members.iter().enumerate() {
                            let offset = turn * Vec3::from(m.offset);
                            let p = stand.spot + offset.xz();
                            let d = p - from.xz();
                            let along = if speed == 0.0 { 0.0 } else { d.dot(dir.xz()) / (speed * speed) };
                            let size = stand.scale * m.scale;
                            if (d - dir.xz() * along.max(0.0)).length_squared() > size * size {
                                continue;
                            }
                            if edits.removed(PlantId::generated(key, Layer::Tree, number as u64, i as u32)) {
                                continue;
                            }
                            let world = self.world();
                            let (ground, slope) = edits.surface(world, p, Detail::Trees);
                            let mut y = ground + offset.y;
                            if world.land.forest_floor {
                                y -= size * (0.08 + (0.13 * m.crown.radius).clamp(0.22, 0.85) * slope.length());
                            }
                            test(Solid::trunk(Vec3::new(p.x, y, p.y), size, &m.crown));
                        }
                    }
                }
            }
        }
        best
    }

    fn in_world(&self, [x, z]: [i32; 2]) -> bool {
        let half = self.biome.side / 2;
        (-half..half).contains(&x) && (-half..half).contains(&z)
    }

    // A changed recipe may renumber members. Never search another stand,
    // even across a seam. Ignore Y so a height stroke cannot detach an edit.
    fn resolve(&self, id: PlantId, [x, _, z]: [f32; 3]) -> Result<PlantId, Reason> {
        if !self.in_world(id.cell()) {
            return Err(Reason::Outside);
        }
        let key = Node { x: id.x, z: id.z, level: 0 };
        if id.layer == Layer::Bush && id.number >= self.population(key).1 {
            return Err(Reason::Density);
        }
        if id.layer != Layer::Tree {
            return Ok(id);
        }
        let entry = self.stands(key);
        let index = usize::try_from(id.number).map_err(|_| Reason::Density)?;
        let stand = entry.get().unwrap().groups.get(index).ok_or(Reason::Density)?;
        let turn = Mat3::from_rotation_y(stand.yaw) * stand.scale;
        let at = Vec2::new(x, z);
        self.biome.groups[stand.group]
            .members
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let offset = turn * Vec3::from(m.offset);
                let distance = at.distance_squared(stand.spot + Vec2::new(offset.x, offset.z));
                (distance <= 1.5 * 1.5).then_some((distance, i as u32))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1 != id.member).cmp(&(b.1 != id.member))))
            .map(|(_, member)| PlantId { member, ..id })
            .ok_or(Reason::StandChanged)
    }

    pub(super) fn gone_plants(&self) -> Vec<Gone> {
        let Some(edits) = &self.edits else { return vec![] };
        let mut gone = Vec::new();
        for (key, cell) in edits.plants() {
            for (&(seed, id), &p) in &cell.removed {
                let reason = if seed != self.biome.seed { Some(Reason::OtherSeed) } else { self.resolve(id, p).err() };
                if let Some(reason) = reason {
                    gone.push(Gone { id, seed: Some(seed), reason });
                }
            }
            for (&id, plant) in &cell.added {
                let reason = if !self.in_world(key) {
                    Reason::Outside
                } else if self.biome.names.contains(&plant.model) {
                    continue;
                } else {
                    Reason::MissingModel
                };
                gone.push(Gone { id, seed: None, reason });
            }
        }
        gone
    }

    pub(super) fn changes(&self, key: Node, snapshot: Snapshot) -> Changes {
        let mut removed = BTreeSet::new();
        let mut stands = BTreeSet::new();
        for cell in snapshot.neighbours() {
            for (&(seed, id), &p) in &cell.removed {
                if seed != self.biome.seed || (key.level > 0 && id.layer != Layer::Rock) {
                    continue;
                }
                if let Ok(id) = self.resolve(id, p) {
                    if id.layer == Layer::Tree {
                        stands.insert((id.x, id.z, id.number));
                    }
                    removed.insert(id);
                }
            }
        }
        Changes { paint: snapshot.raised(), snapshot, removed, stands }
    }

    fn crown(&self, template: usize) -> Option<&CrownProfile> {
        self.biome.groups.iter().flat_map(|g| &g.members).find(|m| m.template == template).map(|m| &m.crown)
    }

    pub(super) fn add_crowns(&self, field: &mut super::super::canopy::Field, detail: Detail, changes: &Changes) {
        if detail != Detail::Canopy {
            return;
        }
        for cell in changes.snapshot.neighbours() {
            for (id, plant) in &cell.added {
                if id.layer != Layer::Tree || !self.in_world(id.cell()) {
                    continue;
                }
                let Some(i) = self.biome.names.iter().position(|n| *n == plant.model) else { continue };
                let [x, _, z] = plant.position;
                if let Some(crown) = self.crown(i) {
                    field.cover(Vec2::new(x, z), plant.scale, plant.yaw, crown, u32::MAX);
                }
            }
        }
    }

    pub(super) fn apply_plants(&self, key: Node, detail: Detail, changes: &Changes, cell: &mut Cell, records: &mut Plants) {
        if key.level != 0 {
            return;
        }
        let home = [key.x, key.z];
        for id in &changes.removed {
            if id.cell() == home && id.layer == Layer::Tree {
                cell.trees = cell.trees.saturating_sub(1);
            }
        }
        let Some(delta) = changes.snapshot.cell(key) else { return };
        for (&id, plant) in &delta.added {
            let Some(template) = self.biome.names.iter().position(|n| *n == plant.model) else { continue };
            let placement = placed(template, Vec3::from(plant.position), plant.yaw, plant.scale, Vec2::ZERO, u32::MAX);
            match id.layer {
                Layer::Tree => {
                    cell.trees += 1;
                    if let Some(crown) = self.crown(template) {
                        if detail == Detail::Canopy {
                            cell.surface_trees += 1;
                            continue;
                        }
                        if detail == Detail::Trees {
                            records.tree(id, &placement, crown);
                        }
                    } else if detail == Detail::Trees {
                        records.cover(id, &placement);
                    }
                }
                layer => {
                    if layer == Layer::Bush {
                        cell.bushes += 1;
                    }
                    if !detail.undergrowth() && layer != Layer::Rock {
                        continue;
                    }
                    if detail == Detail::Trees {
                        records.cover(id, &placement);
                    }
                }
            }
            cell.plants.push(placement);
        }
    }
}
