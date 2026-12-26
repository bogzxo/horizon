//! Making way for each other.
use glam::{Vec2, Vec3};
use navmesh_rs::crowd::{OrcaAgent, OrcaParams, OrcaScratch, orca_velocity};
use navmesh_rs::{Limits, Workspace};

/// Seconds ahead for which nobody wants to run into somebody else.
const SOON: f32 = 1.0;
/// Metres to whoever is so far away that it doesn't matter yet, at most.
const FARTHEST: f32 = 8.0;
/// How many others somebody looks at.
const MOST: u16 = 12;
/// Two who walk straight at each other would both stop. So everybody goes a little to the right when somebody is near, by this
/// share of their speed.
const RIGHT: f32 = 0.06;

/// Somebody who walks, or stands in the way of others who do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walker {
    /// Their feet.
    pub at: Vec3,
    /// How fast they are now, along x and z.
    pub velocity: Vec2,
    /// How fast they want to be.
    pub wish: Vec2,
    pub radius: f32,
    pub height: f32,
    /// How fast they can be.
    pub speed: f32,
    /// Whether they go around others at all.
    pub gives_way: bool,
}

impl Walker {
    fn agent(&self) -> OrcaAgent {
        // Wide enough for the avoidance to have something to work with, and never faster than it takes.
        let speed = self.speed.clamp(0.01, 1000.0);
        OrcaAgent {
            position: [self.at.x, self.at.z],
            velocity: self.velocity.clamp_length_max(speed * 2.0).to_array(),
            preferred_velocity: self.wish.clamp_length_max(speed).to_array(),
            radius: self.radius.clamp(0.01, 100.0),
            max_speed: speed,
        }
    }

    fn is_real(&self) -> bool {
        self.at.is_finite() && self.velocity.is_finite() && self.wish.is_finite() && self.at.abs().max_element() < 1.0e6
    }

    fn reach(&self) -> f32 {
        self.radius + self.speed * SOON
    }
}

/// All who walk in one world at one moment. It keeps only its memory from one time to the next.
pub struct Throng {
    ws: Workspace,
    scratch: OrcaScratch,
    /// By their place along x.
    order: Vec<u32>,
    near: Vec<u32>,
    others: Vec<OrcaAgent>,
}

impl Default for Throng {
    fn default() -> Self {
        let ws = Workspace::with_limits(Limits { max_bytes: 1 << 20, ..Limits::default() });
        Self { ws, scratch: OrcaScratch::default(), order: Vec::new(), near: Vec::new(), others: Vec::new() }
    }
}

impl Throng {
    /// Gives each of them, in their order, how fast to go so that nobody runs into anybody. What comes of it depends only on
    /// what is given, so the same walkers have to come in the same order.
    pub fn make_way(&mut self, walkers: &[Walker], seconds: f32, go: &mut Vec<Vec2>) {
        go.clear();
        go.extend(walkers.iter().map(|walker| walker.wish));
        if !(seconds > 1.0e-4 && seconds.is_finite()) || walkers.len() < 2 {
            return;
        }
        let mut params = OrcaParams::default();
        (params.time_horizon, params.max_neighbours) = (SOON, MOST);
        self.order.clear();
        self.order.extend((0..walkers.len() as u32).filter(|at| walkers[*at as usize].is_real()));
        let x = |at: u32| walkers[at as usize].at.x;
        self.order.sort_unstable_by(|a, b| x(*a).total_cmp(&x(*b)).then(a.cmp(b)));
        let widest = walkers.iter().map(Walker::reach).fold(0.0, f32::max).min(FARTHEST);
        for rank in 0..self.order.len() {
            let number = self.order[rank];
            let me = &walkers[number as usize];
            // Whoever stands and wants to go on standing has nothing to go around.
            if !me.gives_way || me.wish == Vec2::ZERO && me.velocity == Vec2::ZERO {
                continue;
            }
            let reach = (me.reach() + widest).min(FARTHEST);
            let close = |other: &&u32| (x(**other) - me.at.x).abs() < reach;
            let around = self.order[..rank].iter().rev().take_while(close).chain(self.order[rank + 1..].iter().take_while(close));
            self.near.clear();
            self.near.extend(around.copied().filter(|other| {
                let other = &walkers[*other as usize];
                // Nobody bumps into who is on the floor above.
                let up = other.at.y - me.at.y;
                up < me.height && -up < other.height && (other.at.z - me.at.z).abs() < reach
            }));
            if self.near.is_empty() {
                continue;
            }
            self.near.sort_unstable();
            self.others.clear();
            self.others.extend(self.near.iter().map(|other| walkers[*other as usize].agent()));
            let mut agent = me.agent();
            // Right of where one looks along x and z, with y up, is (-z, x).
            let wish = Vec2::from_array(agent.preferred_velocity);
            agent.preferred_velocity = (wish + Vec2::new(-wish.y, wish.x) * RIGHT).to_array();
            if let Ok(found) = orca_velocity(&mut self.ws, &agent, &self.others, &[], &params, seconds, &mut self.scratch) {
                let found = Vec2::from_array(found);
                if found.is_finite() {
                    go[number as usize] = found;
                }
            }
        }
    }
}
