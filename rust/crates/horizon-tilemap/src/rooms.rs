use glam::Vec2;

use crate::map::TileMap;
use crate::properties::tidy_path;

pub const DOOR_PROPERTY: &str = "door";
pub const ARRIVE_PROPERTY: &str = "arrive";
pub const DIRECTION_PROPERTY: &str = "direction";

#[derive(Clone, Debug)]
pub struct TileMapDoor {
    pub name: String,
    pub target: String,
    pub target_path: String,
    pub arrive_at: String,
    pub direction: Vec2,
    pub position: Vec2,
    pub min: Vec2,
    pub size: Vec2,
    pub leads_index: Option<usize>,
    pub other_room_index: Option<usize>,
    pub other_door_index: Option<usize>,
    stood_in: bool,
    fired: bool,
}

impl TileMapDoor {
    pub fn leads(&self) -> Option<usize> {
        self.leads_index
    }
    pub fn other(&self) -> Option<(usize, usize)> {
        match (self.other_room_index, self.other_door_index) {
            (Some(r), Some(d)) => Some((r, d)),
            _ => None,
        }
    }
    pub fn contains(&self, position: Vec2) -> bool {
        position.x >= self.min.x
            && position.y >= self.min.y
            && position.x < self.min.x + self.size.x
            && position.y < self.min.y + self.size.y
    }
    pub fn landing(&self, tile_size: Vec2) -> Vec2 {
        if self.direction == Vec2::ZERO {
            return self.position;
        }
        let along = self.direction.x.abs() * self.size.x + self.direction.y.abs() * self.size.y;
        let clear = self.direction.x.abs() * tile_size.x + self.direction.y.abs() * tile_size.y;
        self.position - self.direction * (along * 0.5 + clear * 0.35)
    }
}

#[derive(Clone, Debug)]
pub struct TileMapRoom {
    pub map: TileMap,
    pub doors: Vec<TileMapDoor>,
    pub path: String,
    pub name: String,
    pub under: Option<usize>,
    opacity_target: f32,
    fade_from: f32,
    fade_t: f32,
    fade_dur: f32,
    fading: bool,
}

impl TileMapRoom {
    pub fn is_showing(&self) -> bool {
        self.map.opacity > 0.0
    }
    pub fn opacity(&self) -> f32 {
        self.map.opacity
    }
}

pub struct TileMapRooms {
    pub rooms: Vec<TileMapRoom>,
    pub outside: usize,
    pub current: usize,
    pub fade_time: f32,
    pub dim: f32,
    last_walked: Vec2,
    walked: bool,
    entered_handlers: Vec<Box<dyn FnMut(usize, usize, (usize, usize))>>,
}

impl TileMapRooms {
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, crate::map::TileMapError> {
        Self::load_with_origin(path, Vec2::ZERO)
    }

    #[cfg(feature = "content")]
    pub fn load_from_content(
        source: &dyn horizon_content::ContentSource,
        path: &str,
    ) -> Result<Self, crate::map::TileMapError> {
        Self::load_from_content_with_origin(source, path, Vec2::ZERO)
    }

    #[cfg(feature = "content")]
    pub fn load_from_content_with_origin(
        source: &dyn horizon_content::ContentSource,
        path: &str,
        origin: Vec2,
    ) -> Result<Self, crate::map::TileMapError> {
        let mut rooms: Vec<TileMapRoom> = Vec::new();
        let outside = load_room_recursive_with(
            &mut rooms,
            &source.resolve_path(path),
            origin,
            &mut |p, o| TileMap::load_from_content_with_origin(source, p, o),
        )?;
        Ok(Self::finalize_loaded(rooms, outside))
    }

    pub fn load_with_origin(
        path: impl AsRef<std::path::Path>,
        origin: Vec2,
    ) -> Result<Self, crate::map::TileMapError> {
        let mut rooms: Vec<TileMapRoom> = Vec::new();
        let outside = load_room_recursive_with(
            &mut rooms,
            &path.as_ref().to_string_lossy().replace('\\', "/"),
            origin,
            &mut |p, o| TileMap::load_with_origin(std::path::Path::new(p), o),
        )?;
        Ok(Self::finalize_loaded(rooms, outside))
    }

    fn finalize_loaded(mut rooms: Vec<TileMapRoom>, outside: usize) -> Self {
        // resolve door links
        let paths: Vec<String> = rooms.iter().map(|r| r.path.clone()).collect();
        for i in 0..rooms.len() {
            let door_count = rooms[i].doors.len();
            for d in 0..door_count {
                let target_path = rooms[i].doors[d].target_path.clone();
                let leads = paths
                    .iter()
                    .position(|p| p.eq_ignore_ascii_case(&target_path));
                rooms[i].doors[d].leads_index = leads;
            }
        }
        // resolve other doors
        for i in 0..rooms.len() {
            let door_count = rooms[i].doors.len();
            for d in 0..door_count {
                let arrive_at = rooms[i].doors[d].arrive_at.clone();
                let leads = rooms[i].doors[d].leads_index;
                let other = resolve_other(&rooms, i, leads, &arrive_at);
                if let Some((r, od)) = other {
                    rooms[i].doors[d].other_room_index = Some(r);
                    rooms[i].doors[d].other_door_index = Some(od);
                }
            }
        }

        for (i, r) in rooms.iter_mut().enumerate() {
            if i == outside {
                r.map.opacity = 1.0;
                r.opacity_target = 1.0;
            } else {
                r.map.opacity = 0.0;
                r.opacity_target = 0.0;
            }
        }

        Self {
            rooms,
            outside,
            current: outside,
            fade_time: 0.4,
            dim: 0.25,
            last_walked: Vec2::ZERO,
            walked: false,
            entered_handlers: Vec::new(),
        }
    }

    pub fn outside(&self) -> &TileMapRoom {
        &self.rooms[self.outside]
    }
    pub fn outside_mut(&mut self) -> &mut TileMapRoom {
        &mut self.rooms[self.outside]
    }
    pub fn current(&self) -> &TileMapRoom {
        &self.rooms[self.current]
    }
    pub fn current_mut(&mut self) -> &mut TileMapRoom {
        &mut self.rooms[self.current]
    }
    pub fn room(&self, index: usize) -> &TileMapRoom {
        &self.rooms[index]
    }
    pub fn room_mut(&mut self, index: usize) -> &mut TileMapRoom {
        &mut self.rooms[index]
    }

    pub fn on_entered(&mut self, handler: impl FnMut(usize, usize, (usize, usize)) + 'static) {
        self.entered_handlers.push(Box::new(handler));
    }

    pub fn door_at(&self, position: Vec2) -> Option<usize> {
        let room = &self.rooms[self.current];
        room.doors.iter().position(|d| d.contains(position))
    }

    pub fn walk(&mut self, position: Vec2) -> Option<(usize, usize)> {
        let moved = if self.walked {
            position - self.last_walked
        } else {
            Vec2::ZERO
        };
        self.last_walked = position;
        self.walked = true;

        let mut through: Option<usize> = None;
        let door_count = self.rooms[self.current].doors.len();
        for i in 0..door_count {
            let door = &mut self.rooms[self.current].doors[i];
            let stood = door.contains(position);
            door.stood_in = stood;
            if !stood {
                door.fired = false;
                continue;
            }
            if door.fired || through.is_some() {
                continue;
            }
            if door.direction != Vec2::ZERO && moved.dot(door.direction) <= 0.02 {
                continue;
            }
            door.fired = true;
            through = Some(i);
        }

        if let Some(di) = through {
            let room_idx = self.current;
            self.enter((room_idx, di), Some(position));
            return Some((room_idx, di));
        }
        None
    }

    pub fn enter(&mut self, door: (usize, usize), at: Option<Vec2>) -> Option<(usize, usize)> {
        let (room_idx, door_idx) = door;
        if room_idx != self.current {
            return None;
        }
        let (leads, other_room, other_door) = {
            let d = &self.rooms[room_idx].doors[door_idx];
            (d.leads_index, d.other_room_index, d.other_door_index)
        };
        let Some(into) = leads else {
            return None;
        };
        let Some(arrival_room) = other_room else {
            return None;
        };
        let Some(arrival_door) = other_door else {
            return None;
        };
        if into == self.current {
            return None;
        }

        let left = self.current;
        let at_pos = at.unwrap_or(self.rooms[room_idx].doors[door_idx].position);
        let arrival_landing = self.rooms[arrival_room].doors[arrival_door]
            .landing(self.rooms[arrival_room].map.tile_size);
        let arrival_pos = self.rooms[arrival_room].doors[arrival_door].position;

        if self.rooms[left].under == Some(into) {
            self.rooms[left].under = None;
        } else {
            if !self.rooms[into].is_showing() {
                // place room so arrival landing matches entry position
                let place_at = at_pos + arrival_pos - arrival_landing;
                self.place_door_at((arrival_room, arrival_door), place_at);
            }
            self.rooms[into].under = Some(left);
        }

        // fade targets
        for i in 0..self.rooms.len() {
            let target = if i == into {
                1.0
            } else if self.lies_over(into, i) {
                self.dim
            } else if self.rooms[i].is_showing() {
                0.0
            } else {
                self.rooms[i].map.opacity
            };
            self.set_fade(i, target);
        }

        // clear arrival door fired/stood
        self.rooms[arrival_room].doors[arrival_door].stood_in = false;
        self.rooms[arrival_room].doors[arrival_door].fired = false;
        self.last_walked = self.rooms[arrival_room].doors[arrival_door]
            .landing(self.rooms[arrival_room].map.tile_size);

        self.current = into;
        // fire handlers
        // Note: handlers receive (into, left, through_door)
        let mut handlers = std::mem::take(&mut self.entered_handlers);
        for h in &mut handlers {
            h(into, left, (room_idx, door_idx));
        }
        self.entered_handlers = handlers;
        Some((arrival_room, arrival_door))
    }

    pub fn place_door_at(&mut self, door: (usize, usize), position: Vec2) {
        let (ri, di) = door;
        let door_pos = self.rooms[ri].doors[di].position;
        let shift = position - door_pos;
        self.rooms[ri].map.relocate(shift);
        for d in &mut self.rooms[ri].doors {
            d.position += shift;
            d.min += shift;
        }
    }

    fn lies_over(&self, top: usize, other: usize) -> bool {
        let mut under = self.rooms[top].under;
        while let Some(u) = under {
            if u == other {
                return true;
            }
            under = self.rooms[u].under;
        }
        false
    }

    fn set_fade(&mut self, room: usize, target: f32) {
        let r = &mut self.rooms[room];
        if (r.opacity_target - target).abs() < 0.0001 && !r.fading {
            return;
        }
        r.fade_from = r.map.opacity;
        r.opacity_target = target;
        r.fade_t = 0.0;
        r.fade_dur = self.fade_time;
        r.fading = (r.fade_from - target).abs() > 0.0001;
        if !r.fading || r.fade_dur <= 0.0 {
            r.map.opacity = target;
            r.fading = false;
        }
    }

    pub fn update_state(&mut self, dt: f32) {
        for r in &mut self.rooms {
            if dt > 0.0 {
                r.map.update(dt);
            }
            if !r.fading {
                continue;
            }
            if r.fade_dur <= 0.0 {
                r.map.opacity = r.opacity_target;
                r.fading = false;
                continue;
            }
            r.fade_t += dt;
            let t = (r.fade_t / r.fade_dur).clamp(0.0, 1.0);
            // OutQuad easing like C# test expects (Tween.To(...).SetEasing(Easing.OutQuad))
            let eased = 1.0 - (1.0 - t) * (1.0 - t);
            r.map.opacity = r.fade_from + (r.opacity_target - r.fade_from) * eased;
            if t >= 1.0 {
                r.map.opacity = r.opacity_target;
                r.fading = false;
            }
        }
    }

    /// Helper matching C#'s static Resolve.
    pub fn resolve(map_path: &str, file: &str) -> String {
        let directory = std::path::Path::new(&map_path.replace('\\', "/"))
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let joined = if directory.is_empty() {
            file.to_owned()
        } else {
            format!("{directory}/{file}")
        };
        tidy_path(&joined)
    }

    pub fn direction_of(direction: &str) -> Vec2 {
        match direction.trim().to_ascii_lowercase().as_str() {
            "up" | "north" => Vec2::new(0.0, 1.0),
            "down" | "south" => Vec2::new(0.0, -1.0),
            "left" | "west" => Vec2::new(-1.0, 0.0),
            "right" | "east" => Vec2::new(1.0, 0.0),
            _ => Vec2::ZERO,
        }
    }
}

fn load_room_recursive_with<F>(
    rooms: &mut Vec<TileMapRoom>,
    path: &str,
    origin: Vec2,
    loader: &mut F,
) -> Result<usize, crate::map::TileMapError>
where
    F: FnMut(&str, Vec2) -> Result<TileMap, crate::map::TileMapError>,
{
    let path = tidy_path(path);
    if let Some(existing) = rooms
        .iter()
        .position(|r| r.path.eq_ignore_ascii_case(&path))
    {
        return Ok(existing);
    }
    let map = loader(&path, origin)?;
    let mut doors = Vec::new();
    for obj in &map.objects {
        if !obj.properties.has(DOOR_PROPERTY) {
            continue;
        }
        let target = obj.properties.get_string(DOOR_PROPERTY, "");
        let target_path = TileMapRooms::resolve(&path, &target);
        let arrive_at = obj.properties.get_string(ARRIVE_PROPERTY, "");
        let direction =
            TileMapRooms::direction_of(&obj.properties.get_string(DIRECTION_PROPERTY, ""));
        let size = if obj.size.x <= 0.0 || obj.size.y <= 0.0 {
            map.tile_size
        } else {
            obj.size
        };
        let min = obj.position - size * 0.5;
        doors.push(TileMapDoor {
            name: obj.name.clone(),
            target,
            target_path,
            arrive_at,
            direction,
            position: obj.position,
            min,
            size,
            leads_index: None,
            other_room_index: None,
            other_door_index: None,
            stood_in: false,
            fired: false,
        });
    }
    let name = map.properties.get_string(
        "name",
        std::path::Path::new(&map.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&map.path),
    );
    let idx = rooms.len();
    rooms.push(TileMapRoom {
        map,
        doors,
        path: path.clone(),
        name,
        under: None,
        opacity_target: 0.0,
        fade_from: 0.0,
        fade_t: 0.0,
        fade_dur: 0.0,
        fading: false,
    });

    // load linked maps
    let door_targets: Vec<String> = rooms[idx]
        .doors
        .iter()
        .map(|d| d.target_path.clone())
        .collect();
    for t in door_targets {
        if t.is_empty() {
            continue;
        }
        let _ = load_room_recursive_with(rooms, &t, origin, loader)?;
    }
    Ok(idx)
}

fn resolve_other(
    rooms: &[TileMapRoom],
    room_idx: usize,
    leads: Option<usize>,
    arrive_at: &str,
) -> Option<(usize, usize)> {
    let behind = leads?;
    if !arrive_at.is_empty() {
        let di = rooms[behind]
            .doors
            .iter()
            .position(|d| d.name.eq_ignore_ascii_case(arrive_at))?;
        return Some((behind, di));
    }
    let di = rooms[behind]
        .doors
        .iter()
        .position(|d| d.leads_index == Some(room_idx))?;
    Some((behind, di))
}
