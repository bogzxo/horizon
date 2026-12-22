use glam::Vec2;

use crate::map::{TileMap, TileMapLayerKind, TileMapResolvedCell};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileMapMove {
    Walk,
    Jump,
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileMapAgent {
    pub size: Vec2,
    pub walks: bool,
    pub jump_height: f32,
    pub jump_distance: f32,
}

impl TileMapAgent {
    pub fn new(size: Vec2) -> Self {
        Self {
            size,
            walks: true,
            jump_height: 0.0,
            jump_distance: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileMapPathStep {
    pub position: Vec2,
    pub x: i32,
    pub y: i32,
    pub movement: TileMapMove,
}

pub struct TileMapPathfinder {
    map: TileMapSnapshot,
}

#[derive(Clone)]
struct TileMapSnapshot {
    width: i32,
    height: i32,
    left: i32,
    top: i32,
    tile_size: Vec2,
    origin: Vec2,
    solid: Vec<bool>,
}

impl TileMapPathfinder {
    pub fn new(
        map: &TileMap,
        is_solid: Option<&dyn Fn(&TileMapResolvedCell, &crate::map::TileMapLayer) -> bool>,
    ) -> Self {
        let width = map.width;
        let height = map.height;
        let left = map.left;
        let top = map.top;
        let mut solid = vec![false; (width.max(0) as usize) * (height.max(0) as usize)];
        for layer in &map.layers {
            if layer.kind != TileMapLayerKind::Tiles {
                continue;
            }
            for row in 0..height {
                for col in 0..width {
                    let x = col + left;
                    let y = row + top;
                    let Some(cell) = layer.get_tile_resolved(map, x, y) else {
                        continue;
                    };
                    let wanted = if let Some(f) = is_solid {
                        f(&cell, layer)
                    } else {
                        layer.is_collidable
                            || cell.tile.properties.get_bool("collidable", false)
                            || !cell.tile.collision.is_empty()
                    };
                    if wanted {
                        let idx = (row * width + col) as usize;
                        if idx < solid.len() {
                            solid[idx] = true;
                        }
                    }
                }
            }
        }
        Self {
            map: TileMapSnapshot {
                width,
                height,
                left,
                top,
                tile_size: map.tile_size,
                origin: map.origin,
                solid,
            },
        }
    }

    pub fn is_solid(&self, x: i32, y: i32) -> bool {
        let col = x - self.map.left;
        let row = y - self.map.top;
        if col < 0 || col >= self.map.width || row < 0 || row >= self.map.height {
            return false;
        }
        self.map.solid[(row * self.map.width + col) as usize]
    }

    pub fn can_stand(&self, x: i32, y: i32, agent: &TileMapAgent) -> bool {
        if !self.contains(x, y) || self.is_solid(x, y) || !self.is_solid(x, y + 1) {
            return false;
        }
        self.has_room(x, y, agent)
    }

    fn has_room(&self, x: i32, y: i32, agent: &TileMapAgent) -> bool {
        let rows = ((agent.size.y / self.map.tile_size.y).ceil() as i32).max(1);
        let reach = ((agent.size.x * 0.5 / self.map.tile_size.x).ceil() as i32 - 1).max(0);
        for row in 0..rows {
            for col in -reach..=reach {
                if self.is_solid(x + col, y - row) {
                    return false;
                }
            }
        }
        true
    }

    pub fn feet_of(&self, x: i32, y: i32) -> Vec2 {
        self.tile_to_world(x, y) - Vec2::new(0.0, self.map.tile_size.y * 0.5)
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        let col = x - self.map.left;
        let row = y - self.map.top;
        col >= 0 && row >= 0 && col < self.map.width && row < self.map.height
    }

    fn tile_to_world(&self, x: i32, y: i32) -> Vec2 {
        let pixel = Vec2::new(
            (x as f32 + 0.5) * self.map.tile_size.x,
            (y as f32 + 0.5) * self.map.tile_size.y,
        );
        let pixel_left = self.map.left as f32 * self.map.tile_size.x;
        let pixel_bottom = (self.map.top + self.map.height) as f32 * self.map.tile_size.y;
        self.map.origin + Vec2::new(pixel.x - pixel_left, pixel_bottom - pixel.y)
    }

    fn world_to_tile(&self, world: Vec2) -> (i32, i32) {
        let pixel_left = self.map.left as f32 * self.map.tile_size.x;
        let pixel_bottom = (self.map.top + self.map.height) as f32 * self.map.tile_size.y;
        let p = Vec2::new(
            world.x - self.map.origin.x + pixel_left,
            pixel_bottom - (world.y - self.map.origin.y),
        ) / self.map.tile_size;
        (p.x.floor() as i32, p.y.floor() as i32)
    }

    pub fn nearest_floor(&self, world: Vec2, agent: &TileMapAgent) -> Option<(i32, i32)> {
        let (x, y) = self.world_to_tile(world);
        for drop in 0..=64 {
            if self.can_stand(x, y + drop, agent) {
                return Some((x, y + drop));
            }
            if self.is_solid(x, y + drop) {
                break;
            }
        }
        let mut best: Option<(i32, i32)> = None;
        let mut best_d = f32::MAX;
        for radius in 0i32..=8i32 {
            if best.is_some() {
                break;
            }
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    let dx: i32 = dx;
                    let dy: i32 = dy;
                    if dx.abs().max(dy.abs()) != radius {
                        continue;
                    }
                    if !self.can_stand(x + dx, y + dy, agent) {
                        continue;
                    }
                    let d = self.feet_of(x + dx, y + dy).distance_squared(world);
                    if d < best_d {
                        best_d = d;
                        best = Some((x + dx, y + dy));
                    }
                }
            }
        }
        best
    }

    pub fn try_find_path(
        &self,
        from: Vec2,
        to: Vec2,
        agent: &TileMapAgent,
        out: &mut Vec<TileMapPathStep>,
    ) -> bool {
        out.clear();
        let Some(start) = self.nearest_floor(from, agent) else {
            return false;
        };
        let Some(goal) = self.nearest_floor(to, agent) else {
            return false;
        };
        if start == goal {
            out.push(TileMapPathStep {
                position: self.feet_of(goal.0, goal.1),
                x: goal.0,
                y: goal.1,
                movement: TileMapMove::Walk,
            });
            return true;
        }

        #[derive(Clone, Copy)]
        struct Node {
            pos: (i32, i32),
            f: f32,
        }
        // simple binary-heap-ish via sorted vec (small maps) to avoid Ord hassles
        let mut open: Vec<Node> = vec![Node {
            pos: start,
            f: self.heuristic(start, goal),
        }];
        let mut came: std::collections::HashMap<(i32, i32), ((i32, i32), TileMapMove)> =
            std::collections::HashMap::new();
        let mut cost: std::collections::HashMap<(i32, i32), f32> = std::collections::HashMap::new();
        let mut closed: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
        cost.insert(start, 0.0);

        while !open.is_empty() {
            // pop lowest f
            open.sort_by(|a, b| b.f.partial_cmp(&a.f).unwrap_or(std::cmp::Ordering::Equal));
            let current = open.pop().unwrap().pos;
            if current == goal {
                self.unwind(goal, start, &came, out);
                return true;
            }
            if !closed.insert(current) {
                continue;
            }
            let mut neighbours: Vec<((i32, i32), TileMapMove, f32)> = Vec::new();
            self.neighbours(current.0, current.1, agent, &mut neighbours);
            let so_far = *cost.get(&current).unwrap_or(&0.0);
            for (tile, mv, step_cost) in neighbours {
                if closed.contains(&tile) {
                    continue;
                }
                let through = so_far + step_cost;
                if cost.get(&tile).is_some_and(|k| *k <= through) {
                    continue;
                }
                cost.insert(tile, through);
                came.insert(tile, (current, mv));
                open.push(Node {
                    pos: tile,
                    f: through + self.heuristic(tile, goal),
                });
            }
        }
        false
    }

    fn heuristic(&self, a: (i32, i32), b: (i32, i32)) -> f32 {
        (Vec2::new(a.0 as f32, a.1 as f32) * self.map.tile_size
            - Vec2::new(b.0 as f32, b.1 as f32) * self.map.tile_size)
            .length()
    }

    fn neighbours(
        &self,
        x: i32,
        y: i32,
        agent: &TileMapAgent,
        into: &mut Vec<((i32, i32), TileMapMove, f32)>,
    ) {
        let tile = self.map.tile_size;
        let jump_rows = if agent.jump_height > 0.0 {
            (agent.jump_height / tile.y).floor() as i32
        } else {
            0
        };
        let jump_cols = if agent.jump_distance > 0.0 {
            (agent.jump_distance / tile.x).floor() as i32
        } else {
            0
        };

        for side in [-1i32, 1i32] {
            let beside = x + side;
            if agent.walks {
                if self.can_stand(beside, y, agent) {
                    into.push(((beside, y), TileMapMove::Walk, tile.x));
                    continue;
                }
                if !self.is_solid(beside, y) && self.has_room(beside, y, agent) {
                    for drop in 1..=64 {
                        if self.is_solid(beside, y + drop) {
                            if self.can_stand(beside, y + drop - 1, agent) {
                                into.push((
                                    (beside, y + drop - 1),
                                    TileMapMove::Drop,
                                    (tile.x + drop as f32 * tile.y) * 1.25,
                                ));
                            }
                            break;
                        }
                    }
                }
            }
        }

        if jump_rows <= 0 && jump_cols <= 0 {
            return;
        }
        for dy in -jump_rows..=0 {
            for dx in -jump_cols..=jump_cols {
                if dx == 0 && dy == 0 {
                    continue;
                }
                if dy == 0 && dx.abs() == 1 && self.can_stand(x + dx, y, agent) {
                    continue;
                }
                let tx = x + dx;
                let ty = y + dy;
                if !self.can_stand(tx, ty, agent) || !self.clear_arc(x, y, tx, ty, agent) {
                    continue;
                }
                let distance = Vec2::new(dx as f32 * tile.x, dy as f32 * tile.y).length();
                into.push(((tx, ty), TileMapMove::Jump, distance * 2.0));
            }
        }
    }

    fn clear_arc(
        &self,
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
        agent: &TileMapAgent,
    ) -> bool {
        let peak = from_y.min(to_y) - 1;
        let steps = (to_x - from_x).abs().max(1);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = from_x + ((to_x - from_x) as f32 * t).round() as i32;
            let arc = from_y as f32 + (to_y - from_y) as f32 * t
                - (1.0 - (t * 2.0 - 1.0).abs()) * (from_y - peak) as f32 * 0.5;
            let feet = arc.floor() as i32;
            if !self.has_room(x, feet.min(from_y.max(to_y)), agent) {
                return false;
            }
        }
        true
    }

    fn unwind(
        &self,
        goal: (i32, i32),
        start: (i32, i32),
        came: &std::collections::HashMap<(i32, i32), ((i32, i32), TileMapMove)>,
        out: &mut Vec<TileMapPathStep>,
    ) {
        let mut at = goal;
        while at != start {
            let Some(&(from, mv)) = came.get(&at) else {
                break;
            };
            out.push(TileMapPathStep {
                position: self.feet_of(at.0, at.1),
                x: at.0,
                y: at.1,
                movement: mv,
            });
            at = from;
        }
        out.reverse();
    }
}
