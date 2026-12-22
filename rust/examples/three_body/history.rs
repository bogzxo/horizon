use std::collections::HashMap;

use crate::units::Body;

pub const HISTORY_CAPACITY: usize = 1 << 14;

/// Ring-buffer orbital path for one body, indexed by simulation row.
pub struct Track {
    x: Vec<f64>,
    y: Vec<f64>,
    pub first: usize,
}

impl Track {
    fn new(first: usize) -> Self {
        Self {
            x: vec![0.0; HISTORY_CAPACITY],
            y: vec![0.0; HISTORY_CAPACITY],
            first,
        }
    }

    pub fn at(&self, row: usize) -> (f64, f64) {
        let slot = row & (HISTORY_CAPACITY - 1);
        (self.x[slot], self.y[slot])
    }
}

/// Position history of all bodies across adaptive simulation steps.
pub struct History {
    tracks: HashMap<u64, Track>,
    times: Vec<f64>,
    pub total: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub fn new() -> Self {
        Self {
            tracks: HashMap::new(),
            times: vec![0.0; HISTORY_CAPACITY],
            total: 0,
        }
    }

    pub fn oldest(&self) -> usize {
        self.total.saturating_sub(HISTORY_CAPACITY)
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.total = 0;
    }

    pub fn of_id(&self, id: u64) -> Option<&Track> {
        self.tracks.get(&id)
    }

    pub fn oldest_of(&self, track: &Track) -> usize {
        track.first.max(self.oldest())
    }

    #[allow(dead_code)]
    pub fn time_at(&self, row: usize) -> f64 {
        self.times[row & (HISTORY_CAPACITY - 1)]
    }

    pub fn record(&mut self, time: f64, bodies: &[Body]) {
        if self.tracks.len() > bodies.len() || (!self.tracks.is_empty() && bodies.is_empty()) {
            self.prune(bodies);
        }

        let slot = self.total & (HISTORY_CAPACITY - 1);
        self.times[slot] = time;
        for body in bodies {
            if !self.tracks.contains_key(&body.id) {
                if self.tracks.len() >= bodies.len() {
                    self.prune(bodies);
                }
                self.tracks.insert(body.id, Track::new(self.total));
            }
            if let Some(track) = self.tracks.get_mut(&body.id) {
                track.x[slot] = body.x;
                track.y[slot] = body.y;
            }
        }
        self.total += 1;
    }

    fn prune(&mut self, bodies: &[Body]) {
        self.tracks
            .retain(|id, _| bodies.iter().any(|b| b.id == *id));
    }
}
