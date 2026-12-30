//! The plants of a [`PlantKind3D`]: one component, and as many instances as have grown. Those of a [`Growth3D`] are drawn the same way,
//! and there each of its models has a slot.
//!
//! The component has a slot as a mesh has, which finds its materials, but nothing is drawn at the slot's own place. Its plants have
//! places of their own, without a slot. A block of them is in the list of instances while a camera is near enough to see one of it,
//! so a forest costs as much as what is around the camera. They stand still, and are written when their block comes, when they have
//! grown anew or when the quality has changed.
//!
//! The renderer has room for [`QUEUE_CAP`] things that it sees in one view, and what is beyond that isn't drawn at all, whatever it
//! is. So plants take a share of it and no more. Where there are too many of them around a camera, those far away go first. See
//! [`Room`].

use std::borrow::Cow;
use std::sync::Arc;

use super::*;
use crate::components3d::{Block, Growth3D, Growths3D, Placed, Sown};
use crate::render3d::shadow::MAX_INSTANCES;

/// The most plants there may be around a camera. The rest of [`QUEUE_CAP`] is for everything else that a scene has.
pub(super) const MOST_AROUND: f32 = 0.6 * QUEUE_CAP as f32;
/// How many of them may be of kinds that never thin out.
const MOST_STAYING: f32 = 0.4 * QUEUE_CAP as f32;
/// The renderer asks for so many neighbours in the list at once whether one of them can be seen.
const GROUP: usize = 64;
/// The most places in the list of instances that plants may take, which is more than there are of them, as each block has whole groups
/// of its own. Nothing behind the end of that list is drawn, so half of it is for everything else.
const MOST_PLACES: f32 = 0.5 * MAX_INSTANCES as f32;
/// How many of them may be for kinds that never thin out.
const MOST_PLACES_STAYING: f32 = 0.3 * MAX_INSTANCES as f32;
/// Metres that a block stays for longer than it came, so that nobody who walks to and fro writes it again and again.
const LONGER: f32 = 6.0;
/// Metres up to which no plant goes to make room as long as one further away can.
const NEAR: f32 = 15.0;
/// Metres that a camera moves until the plants around it are counted again, and those after which nothing of the old count matters.
const COUNT_AGAIN: f32 = 1.0;
const JUMP: f32 = 30.0;
/// A view without perspective shows things as large as one with an angle of 60 degrees does from so many times its height away.
/// `ALIKE` in cull.wgsl.
const ALIKE: f32 = 0.866;

/// Where somebody looks from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Eye {
    at: Vec3,
    flat: Option<Flat>,
}

/// A view without perspective. Its camera may stand anywhere on its line of sight, so where it is says nothing about how large
/// something is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Flat {
    ahead: Vec3,
    /// Metres from the middle of the picture to a corner.
    half: f32,
    /// Metres from which a view with perspective shows things as large.
    away: f32,
}

impl Eye {
    pub fn of(camera: &Camera, [wide, high]: [u32; 2]) -> Self {
        let flat = match camera.projection {
            Projection3D::Perspective { .. } => None,
            Projection3D::Orthographic { height } => Some(Flat {
                ahead: camera.rotation * Vec3::NEG_Z,
                half: 0.5 * height * (wide as f32 / high.max(1) as f32).hypot(1.0),
                away: ALIKE * height,
            }),
        };
        Self { at: camera.position, flat }
    }

    /// Metres to the nearest and to the farthest place of a box, or what counts as that.
    fn away(&self, low: Vec3, high: Vec3) -> [f32; 2] {
        match self.flat {
            None => [self.at.distance(self.at.clamp(low, high)), (self.at - low).abs().max((self.at - high).abs()).length()],
            Some(Flat { ahead, half, away }) => {
                let to = (low + high) * 0.5 - self.at;
                let beside = (to - ahead * ahead.dot(to)).length() - (high - low).length() * 0.5 - half;
                [away + beside.max(0.0); 2]
            }
        }
    }

    pub fn distance(&self, at: Vec3) -> f32 {
        self.away(at, at)[0]
    }
}

/// How far away plants are drawn, so that there are no more of them than there is room for.
///
/// Both numbers go in steps of a twelfth, and none of them goes back before there is some room to spare. So the last plants don't come
/// and go while somebody walks, and which are there only changes now and then.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Room {
    /// Steps by which those that thin out end earlier.
    thinner: u32,
    /// The same for those that don't, which only happens if there are far too many of them. With 0 they are there at every distance.
    fewer: u32,
}

impl Room {
    /// Metres for the first of the steps of `fewer`.
    const FAR: f32 = 512.0;
    const MOST_THINNER: u32 = 64;
    const MOST_FEWER: u32 = 72;

    /// Metres after which a plant with this `need` isn't drawn any more. The reach of all gets shorter by the same share, but not
    /// below [`NEAR`] until that doesn't help any longer.
    fn reach(self, kind: &PlantKind3D, need: f32) -> f32 {
        let part = |steps: u32| (steps as f32 * -0.125).exp2();
        if !kind.scales_with_quality {
            return if self.fewer == 0 { f32::MAX } else { Self::FAR * part(self.fewer - 1) };
        }
        // A sixteenth of any reach is next to nothing.
        const LAST: u32 = 32;
        let own = kind.reach_of(need);
        (own * part(self.thinner.min(LAST))).max(own.min(NEAR * part(self.thinner.saturating_sub(LAST))))
    }
}

/// The fewest steps with which `count` fits into `room`, but not back before a tenth of it is free. `anew` forgets the steps so far.
fn steps(before: u32, anew: bool, most: u32, room: f32, count: impl Fn(u32) -> f32) -> u32 {
    let mut now = if anew { 0 } else { before };
    while now < most && count(now) > room {
        now += 1;
    }
    while now > 0 && now <= before && !anew && count(now - 1) <= 0.9 * room {
        now -= 1;
    }
    now
}

/// How many plants of a kind are drawn with this much room, of those in `blocks`, whose nearest and farthest places are so far away,
/// and how many places in the list of instances these blocks take.
fn drawn(kind: &PlantKind3D, amount: f32, blocks: &[([f32; 2], &Block)], room: Room) -> [f32; 2] {
    let amount = if kind.scales_with_quality { amount } else { 1.0 };
    let reach: [f32; Block::PARTS] = std::array::from_fn(|part| room.reach(kind, part as f32 * Block::PART));
    let (mut sum, mut places) = (0.0, 0.0);
    for ([near, far], block) in blocks {
        let mut there = 0.0;
        for (part, reach) in reach.iter().enumerate() {
            let wanted = ((amount - part as f32 * Block::PART) / Block::PART).min(1.0);
            if wanted <= 0.0 {
                break;
            }
            // Of a block that the end goes through, those before it.
            let before = if reach >= far { 1.0 } else { ((reach - near) / (far - near).max(1e-3)).clamp(0.0, 1.0) };
            there += f32::from(block.needs[part]) * wanted;
            sum += f32::from(block.needs[part]) * wanted * before;
        }
        // It has those of all its plants until nobody is near enough to any of them.
        if amount > 0.0 && *near <= reach[0] + LONGER {
            places += (there / GROUP as f32).ceil().max(1.0) * GROUP as f32;
        }
    }
    [sum, places]
}

/// How full something is with so many plants in so many places: 1 where one of the two is all there is room for.
fn load([plants, places]: [f32; 2], [most, most_places]: [f32; 2]) -> f32 {
    (plants / most.max(1.0)).max(places / most_places.max(1.0))
}

#[derive(Default)]
pub(super) struct Crop {
    /// What each of them is, apart from where it stands. Not visible while its mesh isn't there.
    pub template: Template,
    /// Whether the template is another one than that of the instances in the list, and whether something about its textures is new.
    is_stale: bool,
    is_new: bool,
    /// What its places in the list were written for.
    shown: Option<Shown>,
    /// The groups in the list of instances that each block has. None for one that is far away.
    at: Vec<Vec<u32>>,
    /// Blocks that have any.
    there: usize,
    /// Blocks whose plants still have to be written in this frame.
    left: Vec<u32>,
}

pub(super) struct Template(pub GpuInstance);

impl Default for Template {
    fn default() -> Self {
        Self(GpuInstance::zeroed())
    }
}

/// What has grown, how many of it are wanted, and how far away.
struct Shown {
    sown: Arc<Sown>,
    amount: f32,
    /// Of the first and of the last of them.
    reach: [f32; 2],
}

impl PartialEq for Shown {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.sown, &other.sown) && self.amount == other.amount && self.reach == other.reach
    }
}

impl Crop {
    /// Its instances have to be written again if they are others now.
    pub fn is_new(&mut self, template: GpuInstance) {
        self.is_stale |= bytemuck::bytes_of(&self.template.0) != bytemuck::bytes_of(&template);
        self.is_new = true;
        self.template.0 = template;
    }
}

/// What decided how many plants there are around the cameras, when that was last counted.
#[derive(Default)]
pub(super) struct Around {
    room: Room,
    eyes: Vec<Eye>,
    amount: f32,
    /// By kind, its slot and its reach.
    kinds: Vec<(u32, Arc<Sown>, f32)>,
    /// Whether the log has it that a kind asks for more than there is room for.
    told: bool,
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
    pub(super) fn plant_crops(&mut self, world: &World, views: &[ViewRequest3D], own: Option<Camera>, look: Option<&Environment3D>) {
        if self.crops.is_empty() {
            return;
        }
        if !views.is_empty() {
            let most = views.iter().map(|request| settings_of(request, look).foliage).fold(0.0, f32::max);
            self.foliage = most.min(MOST_AMOUNT);
            self.eyes.clear();
            self.eyes.extend(views.iter().filter_map(|view| view.camera.or(own).map(|camera| Eye::of(&camera, view.extent))));
        }
        let grown = world.resources.get::<Plants3D>();
        let crops = std::mem::take(&mut self.crops);
        let nothing = self.nothing_sown.clone();
        let covers = world.resources.get::<Growths3D>();
        let kinds: Vec<(u32, Cow<PlantKind3D>, &Arc<Sown>)> = crops
            .iter()
            .filter_map(|at| {
                let slot = self.slots[*at as usize].as_ref()?;
                let (kind, sown) = match world.component::<PlantKind3D>(slot.component) {
                    Some(kind) => (Cow::Borrowed(kind), grown.and_then(|grown| grown.sown(slot.component))),
                    None => {
                        let number = slot.number as usize;
                        let kind = world.component::<Growth3D>(slot.component)?.plant(number)?;
                        (Cow::Owned(kind), covers.and_then(|covers| covers.sown(slot.component, number)))
                    }
                };
                let is_shown = slot.crop.as_ref()?.template.0.flags & INSTANCE_VISIBLE != 0;
                Some((*at, kind, sown.filter(|_| is_shown).unwrap_or(&nothing)))
            })
            .collect();
        let kinds: Vec<_> = kinds.iter().map(|(at, kind, sown)| (*at, &**kind, *sown)).collect();
        let room = self.room_around(&kinds);
        // The list never gets shorter. So all that go give their places back before one comes, or a camera that jumps from one forest
        // into another would leave a list with room for both.
        for (at, kind, sown) in &kinds {
            self.clear_crop(*at as usize, kind, sown, room);
        }
        for (at, kind, sown) in kinds {
            self.plant_crop(at as usize, kind, sown, room);
        }
        self.crops = crops;
    }

    /// Counts the plants around the cameras, if somebody has moved or something has grown since. Only blocks count that somebody is
    /// near enough to, so a field far away takes no room from another.
    fn room_around(&mut self, kinds: &[(u32, &PlantKind3D, &Arc<Sown>)]) -> Room {
        let Around { room, eyes, amount, kinds: before, told } = &mut self.around;
        let same_kinds = before.len() == kinds.len()
            && before.iter().zip(kinds).all(|((at, sown, reach), (now, kind, grown))| at == now && Arc::ptr_eq(sown, grown) && *reach == kind.reach_of(0.0));
        let moved = |by: f32| {
            eyes.len() != self.eyes.len() || eyes.iter().zip(&self.eyes).any(|(old, new)| old.at.distance(new.at) > by || old.flat != new.flat)
        };
        let is_other = !same_kinds || *amount != self.foliage;
        if !is_other && !moved(COUNT_AGAIN) {
            return *room;
        }
        let anew = is_other || moved(JUMP);
        let around: Vec<Vec<_>> = kinds
            .iter()
            .map(|(_, kind, sown)| {
                let far = kind.reach_of(0.0);
                let away = |low: Vec3, high: Vec3| {
                    self.eyes.iter().map(|eye| eye.away(low, high)).fold([f32::MAX; 2], |a, b| [a[0].min(b[0]), a[1].min(b[1])])
                };
                if sown.blocks.is_empty() || away(sown.low, sown.high)[0] > far {
                    return Vec::new();
                }
                sown.blocks.iter().map(|block| (away(block.low, block.high), block)).filter(|(away, _)| away[0] <= far).collect()
            })
            .collect();
        let count = |scales_with_quality: bool, room: Room| -> [f32; 2] {
            let of = kinds.iter().zip(&around).filter(|((_, kind, _), _)| kind.scales_with_quality == scales_with_quality);
            of.map(|((_, kind, _), blocks)| drawn(kind, self.foliage, blocks, room)).fold([0.0; 2], |a, b| [a[0] + b[0], a[1] + b[1]])
        };
        // Those that hide somebody have their room first.
        let staying = |fewer: u32| load(count(false, Room { fewer, ..Room::default() }), [MOST_STAYING, MOST_PLACES_STAYING]);
        room.fewer = steps(room.fewer, anew, Room::MOST_FEWER, 1.0, staying);
        let taken = count(false, *room);
        let left = [MOST_AROUND - taken[0], MOST_PLACES - taken[1]];
        room.thinner = steps(room.thinner, anew, Room::MOST_THINNER, 1.0, |thinner| load(count(true, Room { thinner, ..Room::default() }), left));
        (*eyes, *amount) = (self.eyes.clone(), self.foliage);
        *before = kinds.iter().map(|(at, kind, sown)| (*at, (*sown).clone(), kind.reach_of(0.0))).collect();
        if room.fewer > 0 && !*told {
            *told = true;
            let many = |(_, sown): &(&PlantKind3D, &Arc<Sown>)| sown.places.len();
            let staying = kinds.iter().filter(|(_, kind, _)| !kind.scales_with_quality).map(|(_, kind, sown)| (*kind, *sown));
            if let Some((kind, sown)) = staying.max_by_key(many) {
                crate::core::log_warning!(
                    "{} plants of {} are never thinned out and exceed the plant limit together with others of this type. Plants farther than {:.0} m aren't rendered. Increase `spacing`, or for sparse plants reduce `share` and increase `density`.",
                    sown.places.len(),
                    kind.asset.as_str(),
                    room.reach(kind, 0.0)
                );
            }
        }
        *room
    }

    /// Gives back the places that a kind doesn't need any more, and finds the blocks that have to be written.
    fn clear_crop(&mut self, at: usize, kind: &PlantKind3D, sown: &Arc<Sown>, room: Room) {
        let Some(mut crop) = self.slots[at].as_mut().and_then(|slot| slot.crop.take()) else { return };
        // One that never goes is the same in every quality.
        let amount = if kind.scales_with_quality { self.foliage } else { 1.0 };
        let reach = room.reach(kind, 0.0);
        let now = Shown { sown: sown.clone(), amount, reach: [reach, room.reach(kind, MOST_AMOUNT)] };
        let same = !crop.is_stale && crop.shown.as_ref() == Some(&now);
        // The blocks with other plants than before. While somebody paints that is one of a hundred.
        let mut others = vec![];
        if !same {
            // A block goes on in the places it has, so what stands where it stood isn't new to anybody.
            let before = crop.shown.as_ref().map(|shown| shown.sown.clone()).unwrap_or_default();
            let mut old = before.blocks.iter().zip(std::mem::take(&mut crop.at)).peekable();
            let only_sown = !crop.is_stale && crop.shown.as_ref().is_some_and(|shown| (shown.amount, shown.reach) == (now.amount, now.reach));
            for block in &sown.blocks {
                while let Some((_, groups)) = old.next_if(|(old, _)| old.key < block.key) {
                    crop.there -= usize::from(!groups.is_empty());
                    self.give_back(groups);
                }
                let known = old.next_if(|(old, _)| old.key == block.key);
                let stands = |old: &Block| before.places[old.places.clone()] == sown.places[block.places.clone()];
                others.push(!only_sown || !known.as_ref().is_some_and(|(old, _)| stands(old)));
                crop.at.push(known.map(|(_, groups)| groups).unwrap_or_default());
            }
            for (_, groups) in old {
                crop.there -= usize::from(!groups.is_empty());
                self.give_back(groups);
            }
        }
        if !same || crop.is_new {
            self.sights[at] = self.sight_of_crop(at, sown, kind);
            if self.sights[at].is_some() {
                self.seen_anew.push(at as u32);
            }
        }
        let nearest = |low: Vec3, high: Vec3| self.eyes.iter().map(|eye| eye.away(low, high)[0]).fold(f32::MAX, f32::min);
        // Most fields of a large world are nobody's concern.
        if crop.there > 0 || amount > 0.0 && !sown.blocks.is_empty() && nearest(sown.low, sown.high) <= reach {
            let away: Vec<f32> = sown.blocks.iter().map(|block| nearest(block.low, block.high)).collect();
            for (number, ((block, groups), away)) in sown.blocks.iter().zip(&mut crop.at).zip(away).enumerate() {
                let is_there = !groups.is_empty();
                if amount <= 0.0 || away > reach + if is_there { LONGER } else { 0.0 } {
                    if is_there {
                        self.give_back(std::mem::take(groups));
                        crop.there -= 1;
                    }
                } else if !is_there || others.get(number).is_some_and(|is_other| *is_other) {
                    let wanted = groups_of(sown, block, amount);
                    if groups.len() > wanted {
                        let left = groups.split_off(wanted);
                        self.give_back(left);
                    }
                    crop.left.push(number as u32);
                }
            }
        }
        (crop.is_stale, crop.is_new, crop.shown) = (false, false, Some(now));
        if let Some(slot) = &mut self.slots[at] {
            slot.crop = Some(crop);
        }
    }

    /// Writes the blocks that [`clear_crop`](Self::clear_crop) has found.
    fn plant_crop(&mut self, at: usize, kind: &PlantKind3D, sown: &Sown, room: Room) {
        let Some(mut crop) = self.slots[at].as_mut().and_then(|slot| slot.crop.take()) else { return };
        let amount = crop.shown.as_ref().map_or(0.0, |shown| shown.amount);
        for number in std::mem::take(&mut crop.left) {
            let groups = &mut crop.at[number as usize];
            crop.there += usize::from(groups.is_empty());
            self.write_block(&crop.template.0, kind, sown, &sown.blocks[number as usize], groups, amount, room);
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
        room: Room,
    ) {
        let many = groups_of(sown, block, amount);
        while groups.len() < many {
            let group = self.group();
            groups.push(group);
        }
        let mut there = wanted(sown, block, amount);
        for group in groups.iter() {
            for at in *group as usize..*group as usize + GROUP {
                let now = there.next().map_or_else(GpuInstance::zeroed, |placed: &Placed| {
                    instance_of(template, placed, room.reach(kind, placed.need))
                });
                self.write(at, now);
            }
        }
    }

    /// Places for a whole group that the renderer asks at once, so that its plants are neighbours.
    pub(super) fn group(&mut self) -> u32 {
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

    pub(super) fn give_back(&mut self, groups: Vec<u32>) {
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

/// The plants of a block that are there with this amount.
fn wanted<'a>(sown: &'a Sown, block: &Block, amount: f32) -> impl Iterator<Item = &'a Placed> {
    sown.places[block.places.clone()].iter().filter(move |placed| placed.need < amount)
}

/// How many groups they take. One at least, or a block without any would be asked again in every frame.
fn groups_of(sown: &Sown, block: &Block, amount: f32) -> usize {
    wanted(sown, block, amount).count().div_ceil(GROUP).max(1)
}

/// Both marks of plants with parts, which nothing else has, are for one that ends at a distance.
pub(super) const ENDS: u32 = INSTANCE_PART | INSTANCE_WHOLE;

pub(super) fn plant_tint(own: f32) -> u32 {
    let (light, dry) = (0.8 + 0.2 * own, (own * 7.0).fract());
    u32::from_le_bytes([light, light * (1.0 - 0.06 * dry), light * (1.0 - 0.18 * dry), 1.0].map(|v| (v * 255.0).round() as u8))
}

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
    GpuInstance {
        world,
        prev_world: world,
        max_scale: placed.scale * template.max_scale,
        flags,
        tint: plant_tint(placed.own),
        // The last bit is `MARKED`.
        user: reach.to_bits() & !MARKED,
        ..*template
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field of 200 m with a block for each 5 m and so many plants on a square metre, half of them from an amount of 1 on.
    fn meadow(on_a_metre: f32) -> Vec<Block> {
        let each = (on_a_metre * 25.0 / 8.0) as u16;
        let corner = |x: i32, z: i32| Vec3::new(x as f32 * 5.0, 0.0, z as f32 * 5.0);
        let needs = std::array::from_fn(|part| if part < 8 { each } else { 0 });
        let of = |x: i32, z: i32| Block { low: corner(x, z), high: corner(x + 1, z + 1), places: 0..0, needs, key: 0 };
        (-20..20).flat_map(|z| (-20..20).map(move |x| of(x, z))).collect()
    }

    fn seen_from(blocks: &[Block], at: Vec3) -> Vec<([f32; 2], &Block)> {
        let eye = Eye { at, flat: None };
        blocks.iter().map(|block| (eye.away(block.low, block.high), block)).collect()
    }

    #[test]
    fn plants_make_room_from_afar_first() {
        let kind = PlantKind3D { draw_distance: 60.0, ..PlantKind3D::default() };
        let blocks = meadow(60.0);
        let around = seen_from(&blocks, Vec3::ZERO);
        let with = |thinner: u32| drawn(&kind, 2.0, &around, Room { thinner, fewer: 0 })[0];
        assert!(with(0) > MOST_AROUND, "{}", with(0));
        let thinner = steps(0, true, Room::MOST_THINNER, MOST_AROUND, with);
        assert!(with(thinner) <= MOST_AROUND && with(thinner) > 0.8 * MOST_AROUND, "{thinner}: {}", with(thinner));
        let room = Room { thinner, fewer: 0 };
        for need in [0.0, 0.5, 1.0, 1.9] {
            assert!(room.reach(&kind, need) >= NEAR && room.reach(&kind, need) < kind.reach_of(need), "{need}: {}", room.reach(&kind, need));
        }
        // Where even those close by are too many, they go too.
        let blocks = meadow(600.0);
        let around = seen_from(&blocks, Vec3::ZERO);
        let with = |thinner: u32| drawn(&kind, 2.0, &around, Room { thinner, fewer: 0 })[0];
        assert!(with(steps(0, true, Room::MOST_THINNER, MOST_AROUND, with)) <= MOST_AROUND);
    }

    #[test]
    fn bushes_that_never_thin_out_leave_room_for_everything_else() {
        let kind = PlantKind3D { scales_with_quality: false, ..PlantKind3D::default() };
        let mut blocks = meadow(20.0);
        blocks.iter_mut().for_each(|block| block.needs = std::array::from_fn(|part| if part == 0 { 500 } else { 0 }));
        let around = seen_from(&blocks, Vec3::ZERO);
        let with = |fewer: u32| drawn(&kind, 0.35, &around, Room { thinner: 0, fewer })[0];
        assert_eq!(with(0), 800_000.0, "all of them, also with a low quality");
        let fewer = steps(0, true, Room::MOST_FEWER, MOST_STAYING, with);
        assert!(fewer > 0 && with(fewer) <= MOST_STAYING && with(fewer) > 0.8 * MOST_STAYING, "{fewer}: {}", with(fewer));
    }

    #[test]
    fn few_plants_in_many_blocks_leave_places_for_what_comes_later() {
        let kind = PlantKind3D { scales_with_quality: false, ..PlantKind3D::default() };
        // Four in each of 25,600 blocks, so all of them would fit, but not the groups that they are in.
        let mut blocks = meadow(1.0);
        blocks.iter_mut().for_each(|block| block.needs = std::array::from_fn(|part| if part == 0 { 4 } else { 0 }));
        let blocks: Vec<Block> = (0..16)
            .flat_map(|field| {
                let aside = Vec3::X * 200.0 * field as f32;
                blocks.iter().map(move |block| Block { low: block.low + aside, high: block.high + aside, places: 0..0, ..block.clone() })
            })
            .collect();
        let around = seen_from(&blocks, Vec3::ZERO);
        let with = |fewer: u32| drawn(&kind, 1.0, &around, Room { thinner: 0, fewer });
        let room = [MOST_STAYING, MOST_PLACES_STAYING];
        let [plants, places] = with(0);
        assert!(plants <= MOST_STAYING && places > MAX_INSTANCES as f32, "{plants} in {places}");
        let fewer = steps(0, true, Room::MOST_FEWER, 1.0, |fewer| load(with(fewer), room));
        let [plants, places] = with(fewer);
        assert!(plants > 0.0 && places <= MOST_PLACES_STAYING, "{fewer}: {plants} in {places}");
        // The end is as far away as it can be.
        assert!(load(with(fewer - 1), room) > 1.0);
    }

    #[test]
    fn the_last_plants_do_not_come_and_go_while_somebody_walks() {
        let kind = PlantKind3D { draw_distance: 60.0, ..PlantKind3D::default() };
        let blocks = meadow(60.0);
        let (mut now, mut changes) = (0, 0);
        for step in 0..200 {
            let around = seen_from(&blocks, Vec3::new((step as f32 * 0.9).sin() * 4.0, 1.7, step as f32 * 0.02));
            let with = |thinner: u32| drawn(&kind, 2.0, &around, Room { thinner, fewer: 0 })[0];
            let next = steps(now, step == 0, Room::MOST_THINNER, MOST_AROUND, with);
            assert!(with(next) <= MOST_AROUND);
            changes += u32::from(next != now);
            now = next;
        }
        assert!(changes <= 3, "{changes}");
    }

    #[test]
    fn a_view_without_perspective_asks_how_much_it_shows_and_not_where_its_camera_is() {
        let look = |height: f32, up: f32| Camera {
            position: Vec3::Y * up,
            rotation: glam::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            projection: Projection3D::Orthographic { height },
            near: 0.03,
        };
        let eye = Eye::of(&look(20.0, 1000.0), [1920, 1080]);
        assert!((eye.distance(Vec3::new(5.0, 0.0, 3.0)) - 17.32).abs() < 0.01);
        assert!((eye.distance(Vec3::ZERO) - Eye::of(&look(20.0, 3000.0), [1920, 1080]).distance(Vec3::ZERO)).abs() < 0.01);
        assert!(eye.distance(Vec3::X * 60.0) > 50.0, "far beside the picture");
        assert!(Eye::of(&look(200.0, 1000.0), [1920, 1080]).distance(Vec3::ZERO) > 150.0, "everything is small");
    }
}
