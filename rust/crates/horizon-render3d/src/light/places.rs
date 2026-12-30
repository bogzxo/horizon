//! Which lamps shine when a world has more than the card has room for, and where each of them stands in the card's list.
//!
//! Shadows, the bits of a shadow and what taking turns keeps all know a lamp by its place in that list. In the order of the
//! world a lamp that is switched off moves all that come behind it, and every one of them gets its shadow anew. Here a lamp
//! keeps its place as long as it shines, and a place that is left stays dark until another lamp needs one.

use std::collections::HashMap;

use bytemuck::Zeroable;
use glam::Vec3;
use horizon_nanite::gpu::{GpuLight, LIGHT_OMNI};

use crate::api::RenderWorld3D;
use crate::resources::MAX_LIGHTS;

const MOST: usize = MAX_LIGHTS as usize;
/// No lamp, or no place.
const NONE: u32 = u32::MAX;
/// A lamp that shines counts as so much nearer than it is, so two that are about as far away don't take turns.
const STAYS: f32 = 0.85;
/// So many dark places are left as they are, and one more for each lamp.
const LOOSE: usize = 32;

/// What stands in a place without a lamp: nothing that reaches anything, far away from everything.
fn dark() -> GpuLight {
    GpuLight { position: [0.0, -1e7, 0.0], range: 1e-3, kind: LIGHT_OMNI, source_radius: 1e-3, ..Zeroable::zeroed() }
}

/// As long as nobody [told](Self::follow) it of a world, lamps stand in the order of the world.
#[derive(Default)]
pub struct Places {
    is_told: bool,
    /// The lamp in each place, as its number in the world.
    order: Vec<u32>,
    lamps: Vec<GpuLight>,
    /// Who the lamps of the world were in the last frame.
    ids: Vec<u64>,
    changes: u32,
    /// The place of each lamp of the world.
    places: Vec<u32>,
    weights: Vec<(f32, u32)>,
}

impl Places {
    /// Takes in the lamps of a world, and chooses those that are the largest from any of its cameras if there are too many.
    pub fn follow(&mut self, world: &RenderWorld3D) {
        self.is_told = true;
        let many = world.lights.len();
        let named = world.light_ids.len() == many;
        let same = if named { self.ids == world.light_ids } else { self.ids.iter().copied().eq(0..many as u64) };
        if !same || many > MOST {
            self.find(world, same, named);
            if many > MOST {
                self.choose(world);
            }
            self.settle(many);
        }
        self.lamps.clear();
        self.lamps.extend(self.order.iter().map(|at| world.lights.get(*at as usize).copied().unwrap_or_else(dark)));
    }

    /// Leaves the order to the world again.
    pub fn forget(&mut self) {
        if self.is_told {
            *self = Self { changes: self.changes.wrapping_add(1), ..Default::default() };
        }
    }

    /// Finds the place that each lamp of the world had.
    fn find(&mut self, world: &RenderWorld3D, same: bool, named: bool) {
        let many = world.lights.len();
        self.places.clear();
        self.places.resize(many, NONE);
        let taken = self.order.iter().enumerate().filter(|(_, at)| **at != NONE);
        if same {
            for (place, at) in taken {
                self.places[*at as usize] = place as u32;
            }
            return;
        }
        let before: HashMap<u64, u32> = taken.map(|(place, at)| (self.ids[*at as usize], place as u32)).collect();
        self.ids.clear();
        if named {
            self.ids.extend_from_slice(&world.light_ids);
        } else {
            self.ids.extend(0..many as u64);
        }
        for (place, id) in self.places.iter_mut().zip(&self.ids) {
            *place = before.get(id).copied().unwrap_or(NONE);
        }
    }

    /// Takes the places from those that aren't among the nearest. How far away a lamp is counts in its own reach, so one that
    /// lights half of what is in view comes before a candle that is a little nearer.
    fn choose(&mut self, world: &RenderWorld3D) {
        self.weights.clear();
        self.weights.extend(world.lights.iter().zip(&self.places).enumerate().map(|(at, (light, place))| {
            let position = Vec3::from(light.position);
            let near = world.views.iter().map(|view| position.distance_squared(view.camera.position)).reduce(f32::min);
            let far = near.map_or(1.0, |near| near.sqrt() / light.range.max(1e-3));
            let is_dark = light.color.iter().all(|part| *part <= 0.0);
            let far = if is_dark { f32::MAX } else { far.min(f32::MAX) };
            (if *place == NONE { far } else { far * STAYS }, at as u32)
        }));
        self.weights.select_nth_unstable_by(MOST, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, at) in &self.weights[MOST..] {
            self.places[*at as usize] = NONE;
        }
        // Who is chosen and has no place yet gets one afterwards.
        for (_, at) in &self.weights[..MOST] {
            let place = &mut self.places[*at as usize];
            *place = (*place).min(NONE - 1);
        }
    }

    /// Puts the lamps into their places, and those that have none into the first ones that are free.
    fn settle(&mut self, many: usize) {
        let before = std::mem::take(&mut self.order);
        let mut order = vec![NONE; before.len()];
        let waits = |place: u32| if many > MOST { place == NONE - 1 } else { place == NONE };
        for (at, place) in self.places.iter().enumerate().filter(|(_, place)| (**place as usize) < before.len()) {
            order[*place as usize] = at as u32;
        }
        let mut free = 0;
        let mut next = |order: &mut Vec<u32>, at: u32| {
            free += order[free..].iter().take_while(|at| **at != NONE).count();
            if free == order.len() {
                order.push(at);
            } else {
                order[free] = at;
            }
        };
        for at in (0..many).filter(|at| waits(self.places[*at])) {
            next(&mut order, at as u32);
        }
        loop {
            while order.last() == Some(&NONE) {
                order.pop();
            }
            // After a scene of a thousand lamps the card shouldn't go on looking through as many.
            if order.len() <= many.min(MOST) * 2 + LOOSE {
                break;
            }
            let Some(last) = order.pop() else { break };
            next(&mut order, last);
        }
        self.changes = self.changes.wrapping_add(u32::from(order != before));
        self.order = order;
    }

    /// The lamps as they are on the card.
    pub fn now<'a>(&'a self, world: &'a RenderWorld3D) -> &'a [GpuLight] {
        if self.is_told { &self.lamps } else { &world.lights[..world.lights.len().min(MOST)] }
    }

    /// Other values of the world's lamps, in the places they have on the card.
    pub fn of<'a>(&'a self, lights: &'a [GpuLight]) -> impl Iterator<Item = GpuLight> + 'a {
        let plain = if self.is_told { 0 } else { MOST };
        let placed = self.order.iter().map(|at| lights.get(*at as usize).copied().unwrap_or_else(dark));
        placed.chain(lights.iter().take(plain).copied())
    }

    /// Who the lamp in a place is: its id in the world, or its number there if the world has no ids.
    pub fn id(&self, world: &RenderWorld3D, place: usize) -> Option<u64> {
        let at = if self.is_told { *self.order.get(place)? as usize } else { place };
        let named = world.light_ids.len() == world.lights.len();
        if named { world.light_ids.get(at).copied() } else { (at < world.lights.len()).then_some(at as u64) }
    }

    /// Goes up when a place has another lamp.
    pub fn changes(&self) -> u32 {
        self.changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::View3D;

    fn lamp(x: f32) -> GpuLight {
        GpuLight { position: [x, 0.0, 0.0], range: 5.0, color: [1.0; 3], ..Zeroable::zeroed() }
    }

    fn world(ids: impl IntoIterator<Item = u64>) -> RenderWorld3D {
        let light_ids: Vec<_> = ids.into_iter().collect();
        let lights = light_ids.iter().map(|id| lamp(*id as f32)).collect();
        RenderWorld3D { lights, light_ids, ..Default::default() }
    }

    /// Where the lamps on the card stand, which says who they are. Nothing for a place that is dark.
    fn shown(places: &Places, world: &RenderWorld3D) -> Vec<Option<u64>> {
        places.now(world).iter().map(|lamp| (lamp.range > 1.0).then_some(lamp.position[0] as u64)).collect()
    }

    fn look_from(world: &mut RenderWorld3D, x: f32) {
        let mut view = View3D::default();
        view.camera.position = Vec3::new(x, 0.0, 0.0);
        world.views = vec![view];
    }

    #[test]
    fn a_lamp_that_goes_out_moves_no_other() {
        let mut places = Places::default();
        for (ids, expected) in [
            (vec![1, 2, 3, 4], vec![Some(1), Some(2), Some(3), Some(4)]),
            (vec![1, 3, 4], vec![Some(1), None, Some(3), Some(4)]),
            (vec![1, 3, 4, 5], vec![Some(1), Some(5), Some(3), Some(4)]),
            (vec![7, 1, 2, 3, 4, 5], vec![Some(1), Some(5), Some(3), Some(4), Some(7), Some(2)]),
            (vec![7, 1], vec![Some(1), None, None, None, Some(7)]),
            (vec![1], vec![Some(1)]),
            (vec![], vec![]),
        ] {
            let world = world(ids);
            places.follow(&world);
            assert_eq!(shown(&places, &world), expected);
        }
    }

    #[test]
    fn places_change_only_when_somebody_comes_or_goes() {
        let mut places = Places::default();
        places.follow(&world([1, 2]));
        let changes = places.changes();
        let mut moved = world([1, 2]);
        moved.lights[1] = lamp(9.0);
        places.follow(&moved);
        assert_eq!(places.changes(), changes);
        assert_eq!(shown(&places, &moved), [Some(1), Some(9)]);
        // Another order in the world is none on the card.
        let turned = world([2, 1]);
        places.follow(&turned);
        assert_eq!(shown(&places, &turned), [Some(1), Some(2)]);
        assert_eq!(places.of(&turned.lights).collect::<Vec<_>>(), places.now(&turned));
    }

    #[test]
    fn the_nearest_shine_when_there_are_too_many() {
        let many = 3 * MOST as u64;
        let mut world = world(0..many);
        let mut places = Places::default();
        for camera in [0.0, 2000.0, 2001.0, 3071.0, 0.0] {
            look_from(&mut world, camera);
            let before = shown(&places, &world);
            places.follow(&world);
            let now = shown(&places, &world);
            assert_eq!(now.len(), MOST);
            assert!(now.iter().flatten().any(|id| *id == camera as u64), "the one at {camera} is dark");
            let mut each: Vec<_> = now.iter().flatten().collect();
            each.sort();
            each.dedup();
            assert_eq!(each.len(), MOST, "a lamp has two places");
            let stayed = before.iter().zip(&now).filter(|(a, b)| a == b).count();
            let still = before.iter().filter(|id| now.contains(id)).count();
            assert_eq!(stayed, still, "a lamp that still shines has another place");
        }
    }

    /// One step to the side must not take a lamp away and give it back with the next.
    #[test]
    fn two_that_are_as_far_dont_take_turns() {
        let mut world = world(0..2 * MOST as u64);
        let mut places = Places::default();
        look_from(&mut world, 1024.0);
        places.follow(&world);
        let changes = places.changes();
        for step in 0..20 {
            look_from(&mut world, 1024.0 + (step % 2) as f32 * 4.0);
            places.follow(&world);
        }
        assert_eq!(places.changes(), changes);
    }

    #[test]
    fn after_a_thousand_lamps_a_few_stand_close_together() {
        let mut places = Places::default();
        places.follow(&world(0..MOST as u64));
        let few = world([5, 1000, 1023]);
        places.follow(&few);
        let shown = shown(&places, &few);
        assert!(shown.len() <= 3 * 2 + LOOSE, "{}", shown.len());
        assert_eq!(shown.iter().flatten().count(), 3);
    }

    #[test]
    fn without_names_and_untold_the_order_is_that_of_the_world() {
        let mut plain = world(0..5);
        plain.light_ids.clear();
        let mut places = Places::default();
        assert_eq!(places.now(&plain), plain.lights);
        places.follow(&plain);
        assert_eq!(places.now(&plain), plain.lights);
        places.forget();
        assert_eq!(places.of(&plain.lights).collect::<Vec<_>>(), plain.lights);
    }
}
