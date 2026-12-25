//! The plants of a [`PlantKind3D`]: one component, and as many instances as have grown.
//!
//! The component has a slot as a mesh has, which finds its materials, but nothing is drawn at the slot's own place. Its plants have
//! places of their own, without a slot. A block of them is in the list of instances while a camera is near enough to see one of it,
//! so a forest costs as much as what is around the camera. They stand still, and are written when their block comes, when they have
//! grown anew or when the quality has changed.
//!
//! The renderer has room for [`QUEUE_CAP`] things that it sees in one view, and what is beyond that isn't drawn at all. So their
//! reach gets shorter by as much as it takes for all of them around a camera to be fewer than that, wherever the camera is.

use std::sync::Arc;

use super::*;
use crate::components3d::{Block, Placed, Sown};

/// The most plants there may be around a camera. The rest of [`QUEUE_CAP`] is for everything else that a scene has.
pub(super) const MOST_AROUND: f32 = 0.6 * QUEUE_CAP as f32;
/// The renderer asks for so many neighbours in the list at once whether one of them can be seen.
const GROUP: usize = 64;
/// Metres that a block stays for longer than it came, so that nobody who walks to and fro writes it again and again.
const LONGER: f32 = 6.0;

pub(super) struct Crop {
    /// What each of them is, apart from where it stands. Not visible while its mesh isn't there.
    pub template: GpuInstance,
    /// What its places in the list were written for: what has grown, how many of it are wanted, and how much shorter their reach is.
    shown: Option<(Arc<Sown>, f32, f32)>,
    /// The groups in the list of instances that each block has. None for one that is far away.
    at: Vec<Vec<u32>>,
}

impl Default for Crop {
    fn default() -> Self {
        Self { template: GpuInstance::zeroed(), shown: None, at: Vec::new() }
    }
}

impl Crop {
    /// Its instances have to be written again.
    pub fn is_new(&mut self, template: GpuInstance) {
        (self.template, self.shown) = (template, None);
    }
}

/// How many plants there are around a camera at most: `all` of one kind in the world, so many `on_a_metre`, up to metres from the
/// camera that go down evenly from `far` for the first ones to `near` for the last.
fn around(all: usize, on_a_metre: f32, far: f32, near: f32) -> f32 {
    let square = (far * far + far * near + near * near) / 3.0;
    (on_a_metre * std::f32::consts::PI * square).min(all as f32)
}

impl Extractor3D {
    /// Lets the slot of a kind of plants have many places.
    pub(super) fn sow(&mut self, at: usize) {
        if let Some(slot) = &mut self.slots[at]
            && slot.crop.is_none()
        {
            slot.crop = Some(Box::default());
            self.crops.push(at as u32);
        }
    }

    /// Brings the plants of every kind up to date, after the walk. `own` is the camera of a view that has none.
    pub(super) fn plant_crops(&mut self, world: &World, views: &[ViewRequest3D], own: Option<Vec3>, look: Option<&WorldEnvironment3D>) {
        if self.crops.is_empty() {
            return;
        }
        if !views.is_empty() {
            let most = views.iter().map(|request| settings_of(request, look).foliage).fold(0.0, f32::max);
            self.foliage = most.min(MOST_AMOUNT);
            self.eyes.clear();
            self.eyes.extend(views.iter().filter_map(|view| view.camera.map(|camera| camera.position).or(own)));
        }
        let amount = self.foliage;
        let grown = world.resources.get::<Plants3D>();
        let crops = std::mem::take(&mut self.crops);
        let nothing = Arc::new(Sown::default());
        let kinds: Vec<_> = crops
            .iter()
            .filter_map(|at| {
                let slot = self.slots[*at as usize].as_ref()?;
                let kind = world.component::<PlantKind3D>(slot.component)?;
                let sown = grown.and_then(|grown| grown.sown(slot.component));
                let is_shown = slot.crop.as_ref()?.template.flags & INSTANCE_VISIBLE != 0;
                Some((*at, kind, sown.filter(|_| is_shown).unwrap_or(&nothing)))
            })
            .collect();
        // Those that never go have their room first.
        let stay: usize = kinds.iter().filter(|(_, kind, _)| !kind.thins_out).map(|(_, _, sown)| sown.places.len()).sum();
        let go = kinds.iter().filter(|(_, kind, sown)| kind.thins_out && !sown.places.is_empty()).map(|(_, kind, sown)| {
            around(sown.places.len(), kind.on_a_metre(amount), kind.reach_of(0.0), kind.reach_of(amount))
        });
        let (go, room) = (go.sum::<f32>(), (MOST_AROUND - stay as f32).max(0.0));
        let shorter = if go > room { (room / go).sqrt() } else { 1.0 };
        for (at, kind, sown) in kinds {
            self.plant_crop(at as usize, kind, sown, amount, shorter);
        }
        self.crops = crops;
    }

    fn plant_crop(&mut self, at: usize, kind: &PlantKind3D, sown: &Arc<Sown>, amount: f32, shorter: f32) {
        let Some(mut crop) = self.slots[at].as_mut().and_then(|slot| slot.crop.take()) else { return };
        // One that never goes is the same in every quality.
        let (amount, shorter) = if kind.thins_out { (amount, shorter) } else { (1.0, 1.0) };
        let same = crop.shown.as_ref().is_some_and(|(old, was, wide)| Arc::ptr_eq(old, sown) && *was == amount && *wide == shorter);
        if !same {
            if crop.shown.as_ref().is_none_or(|(old, ..)| !Arc::ptr_eq(old, sown)) {
                for groups in std::mem::take(&mut crop.at) {
                    self.give_back(groups);
                }
                crop.at.resize_with(sown.blocks.len(), Vec::new);
            }
            self.sights[at] = self.sight_of_crop(at, sown, kind);
            if self.sights[at].is_some() {
                self.seen_anew.push(at as u32);
            }
        }
        let reach = kind.reach_of(0.0) * shorter;
        for (block, groups) in sown.blocks.iter().zip(&mut crop.at) {
            let away = self.eyes.iter().map(|eye| block.away(*eye)).fold(f32::MAX, f32::min);
            let is_there = !groups.is_empty();
            if away > reach + if is_there { LONGER } else { 0.0 } && kind.thins_out || amount <= 0.0 {
                if is_there {
                    self.give_back(std::mem::take(groups));
                }
            } else if !same || !is_there {
                self.write_block(&crop.template, kind, sown, block, groups, amount, shorter);
            }
        }
        if !same {
            crop.shown = Some((sown.clone(), amount, shorter));
        }
        if let Some(slot) = &mut self.slots[at] {
            slot.crop = Some(crop);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write_block(
        &mut self,
        template: &GpuInstance,
        kind: &PlantKind3D,
        sown: &Sown,
        block: &Block,
        groups: &mut Vec<u32>,
        amount: f32,
        shorter: f32,
    ) {
        let there = || sown.places[block.places.clone()].iter().filter(|placed| placed.need < amount);
        // One group at least, or a block without any would be asked again in every frame.
        let wanted = there().count().div_ceil(GROUP).max(1);
        while groups.len() < wanted {
            let group = self.group();
            groups.push(group);
        }
        let left = groups.split_off(wanted);
        self.give_back(left);
        let mut there = there();
        for group in groups.iter() {
            for at in *group as usize..*group as usize + GROUP {
                let now = there.next().map_or_else(GpuInstance::zeroed, |placed: &Placed| {
                    instance_of(template, placed, kind.reach_of(placed.need) * shorter)
                });
                self.write(at, now);
            }
        }
    }

    /// Places for a whole group that the renderer asks at once, so that its plants are neighbours.
    fn group(&mut self) -> u32 {
        if let Some(group) = self.free_groups.pop() {
            return group;
        }
        while !self.slots.len().is_multiple_of(GROUP) {
            let at = self.another();
            self.free.push(at as u32);
        }
        let first = self.slots.len() as u32;
        for _ in 0..GROUP {
            self.another();
        }
        first
    }

    fn give_back(&mut self, groups: Vec<u32>) {
        for group in groups {
            for at in group as usize..group as usize + GROUP {
                self.write(at, GpuInstance::zeroed());
            }
            self.free_groups.push(group);
        }
    }

    fn sight_of_crop(&self, at: usize, sown: &Sown, kind: &PlantKind3D) -> Option<Sight> {
        let slot = self.slots[at].as_ref()?;
        let textures = slot.textures.filter(|_| !sown.blocks.is_empty())?;
        let header = self.meshes.get(slot.mesh?).1?.mesh.header();
        let scale = kind.scale * (1.0 + kind.scale_spread.clamp(0.0, 1.0));
        let corner = Vec3::from(header.bounds_min).abs().max(Vec3::from(header.bounds_max).abs());
        let room = Vec3::splat(corner.length() * scale);
        let (low, high) = sown.blocks.iter().fold((Vec3::MAX, Vec3::MIN), |(low, high), block| (low.min(block.low), high.max(block.high)));
        Some(Sight { low: low - room, high: high + room, scale, textures })
    }

    /// Gives back the places of a kind that is gone.
    pub(super) fn reap(&mut self, at: usize, crop: Crop) {
        self.crops.retain(|other| *other != at as u32);
        for groups in crop.at {
            self.give_back(groups);
        }
    }
}

/// Both marks of plants with parts, which nothing else has, are for one that ends at a distance.
pub(super) const ENDS: u32 = INSTANCE_PART | INSTANCE_WHOLE;

fn instance_of(template: &GpuInstance, placed: &Placed, reach: f32) -> GpuInstance {
    let matrix = Affine3::from_scale_rotation_translation(Vec3::splat(placed.scale), placed.rotation, placed.at);
    let rows = matrix.matrix3.transpose();
    let t = matrix.translation;
    let world = [rows.x_axis.extend(t.x), rows.y_axis.extend(t.y), rows.z_axis.extend(t.z)].map(Into::into);
    let mut flags = template.flags | ENDS;
    if flags & INSTANCE_SWAYS != 0 {
        flags &= !(63 << INSTANCE_PHASE_SHIFT | 63 << INSTANCE_TURN_SHIFT);
        flags |= phase(t.into()) << INSTANCE_PHASE_SHIFT | turn(&matrix) << INSTANCE_TURN_SHIFT;
    }
    // No two of a meadow have quite the same colour.
    let (light, dry) = (0.8 + 0.2 * placed.own, (placed.own * 7.0).fract());
    let tint = [light, light * (1.0 - 0.06 * dry), light * (1.0 - 0.18 * dry), 1.0].map(|v| (v * 255.0).round() as u8);
    GpuInstance {
        world,
        prev_world: world,
        max_scale: placed.scale * template.max_scale,
        flags,
        tint: u32::from_le_bytes(tint),
        // The last bit is `MARKED`.
        user: reach.to_bits() & !MARKED,
        ..*template
    }
}

#[test]
fn as_many_as_there_is_room_for_stand_around_a_camera() {
    // 25 on a square metre up to 60 m all around.
    let all = around(usize::MAX, 25.0, 60.0, 60.0);
    assert!((all - 25.0 * std::f32::consts::PI * 3600.0).abs() < 10.0, "{all}");
    assert_eq!(around(1000, 25.0, 60.0, 60.0), 1000.0, "a small field has no more than it has");
    // Those that end earlier are fewer.
    assert!(around(usize::MAX, 25.0, 60.0, 20.0) < 0.5 * all);
}
