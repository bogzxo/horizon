//! Where the probes of a volume stand.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};

use super::sight::Ball;
use crate::LightProbeVolume;
use crate::post::OCCLUSION_RADIUS;

/// Volumes a view can ask, as gi.wgsl knows it.
pub const MOST_VOLUMES: usize = 16;
/// Probes of all volumes together. They take 33 MB.
pub const MOST_PROBES: u32 = 32_768;

/// Boxes in which a view is told that its light jumps, see [`Jumps`].
const MOST_JUMPS: usize = 8;

/// `ProbeVolume` in gi.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuVolume {
    to_grid: [[f32; 4]; 3],
    to_world: [[f32; 4]; 3],
    counts: [u32; 3],
    first: u32,
    spacing: [f32; 3],
    blend: f32,
    share: f32,
    pad: [f32; 3],
}

/// The red and the blue share of a colour in 16 bits each, for `thought_tint` in gi.wgsl. 0 stands for no colour.
pub fn tint_of(color: Vec3) -> u32 {
    let sum = color.element_sum();
    if !(sum.is_finite() && sum > 0.0) {
        return 0;
    }
    let [red, _, blue] = (color / sum * 65535.0).round().to_array().map(|share| share as u32);
    (red | blue << 16).max(1)
}

/// `ProbeVolumes` in gi.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuVolumes {
    count: u32,
    /// Columns and rows of the image with the light.
    pub tiles: [u32; 2],
    /// While some probes have no light yet, 1 for a view and 2 for a face of a probe. After that 0 for a view and 3 for a face.
    pub guesses: u32,
    /// Lux from everywhere but the sky where no volume is. What the probes find is multiplied with `gi_intensity` later, and
    /// this comes along, so it is divided by it.
    pub ambient: [f32; 3],
    /// 1 for a frame that follows the one before it and may use its light.
    pub goes_on: f32,
    /// The most lux that a place without light is thought to have, and how much that is known, from 0 to 1.
    pub most: [f32; 2],
    jumps: u32,
    /// Of the light that is only thought to be there, see [`tint_of`]. 0 is white.
    pub tint: u32,
    volumes: [GpuVolume; MOST_VOLUMES],
    /// The low and the high corner of each.
    jump_boxes: [[[f32; 4]; 2]; MOST_JUMPS],
}

impl GpuVolumes {
    /// For a camera. With `all` every volume counts in full, whether it has light yet or not.
    pub fn fill(&mut self, grids: &[Grid], camera: Vec3, all: bool) {
        self.count = grids.len().min(MOST_VOLUMES) as u32;
        for (to, grid) in self.volumes.iter_mut().zip(grids) {
            let to_world = Mat4::from_translation(-camera) * grid.to_world();
            *to = GpuVolume {
                to_grid: rows(&to_world.inverse()),
                to_world: rows(&to_world),
                counts: grid.counts,
                first: grid.first,
                spacing: grid.step.into(),
                blend: grid.volume.blend,
                share: if all { 1.0 } else { grid.share },
                pad: [0.0; 3],
            };
        }
    }

    /// Says where the light of this frame isn't that of the frames before.
    pub fn tell(&mut self, jumps: &Jumps, camera: Vec3) {
        self.jumps = jumps.0.len() as u32;
        for (to, corners) in self.jump_boxes.iter_mut().zip(&jumps.0) {
            *to = corners.map(|corner| (corner - camera).extend(0.0).into());
        }
    }
}

/// Boxes in the world around everything that is lit by probes whose word counts in another way from this frame on: something
/// moved, and what they see of the places around them can't be trusted any more, or can be again. The light there changes in one
/// frame, so nobody may go on with what was found before. Of many boxes those are joined that become least larger by it.
#[derive(Clone, Default)]
pub struct Jumps(pub Vec<[Vec3; 2]>);

impl Jumps {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Around the places that a probe of this grid lights. They reach to the probes beside it, and as the light of a place is
    /// looked up somewhat in front of it, a little further.
    pub fn add(&mut self, grid: &Grid, index: u32) {
        let reach = grid.step + 0.25 * grid.step.max_element();
        let turn = Mat3::from_quat(grid.volume.rotation);
        let half = turn.x_axis.abs() * reach.x + turn.y_axis.abs() * reach.y + turn.z_axis.abs() * reach.z;
        let home = grid.home(index);
        self.join([home - half, home + half]);
    }

    /// Around the places that a thing keeps light from by standing close to them. The probes know nothing of that, but the light of a
    /// pixel is that from the side which is open. From four times its radius on a thing hides next to nothing.
    pub fn beside(&mut self, ball: Ball) {
        let half = Vec3::splat(ball.radius + (4.0 * ball.radius).min(OCCLUSION_RADIUS));
        self.join([ball.center - half, ball.center + half]);
    }

    fn join(&mut self, new: [Vec3; 2]) {
        let holds = |a: &[Vec3; 2], b: &[Vec3; 2]| a[0].cmple(b[0]).all() && a[1].cmpge(b[1]).all();
        if self.0.iter().any(|known| holds(known, &new)) {
            return;
        }
        self.0.retain(|known| !holds(&new, known));
        self.0.push(new);
        if self.0.len() <= MOST_JUMPS {
            return;
        }
        let both = |a: usize, b: usize| [self.0[a][0].min(self.0[b][0]), self.0[a][1].max(self.0[b][1])];
        let volume = |corners: [Vec3; 2]| (corners[1] - corners[0]).element_product();
        let more = |a: usize, b: usize| volume(both(a, b)) - volume(self.0[a]) - volume(self.0[b]);
        let pairs = (1..self.0.len()).flat_map(|b| (0..b).map(move |a| (a, b)));
        let Some((a, b)) = pairs.min_by(|x, y| more(x.0, x.1).total_cmp(&more(y.0, y.1))) else { return };
        self.0[a] = both(a, b);
        self.0.swap_remove(b);
    }
}

pub fn rows(m: &Mat4) -> [[f32; 4]; 3] {
    [0, 1, 2].map(|row| m.row(row).into())
}

pub struct Grid {
    pub volume: LightProbeVolume,
    /// Probes along each axis, at least two.
    pub counts: [u32; 3],
    /// Metres between two of them.
    pub step: Vec3,
    /// The number of the first probe among those of all volumes.
    pub first: u32,
    /// From 0 to 1 once all of its probes have light.
    pub share: f32,
}

/// How many light probes a box of this size has along each axis.
pub fn probe_counts(size: Vec3, spacing: f32) -> [u32; 3] {
    let spacing = if spacing.is_finite() { spacing.max(0.1) } else { 1.0 };
    (size.max(Vec3::splat(0.01)) / spacing).to_array().map(|cells| (cells.round() as u32).clamp(1, MOST_PROBES) + 1)
}

impl Grid {
    pub fn new(volume: LightProbeVolume, first: u32) -> Self {
        let size = (volume.half_extent * 2.0).max(Vec3::splat(0.01));
        let counts = probe_counts(size, volume.spacing);
        let step = size / Vec3::from(counts.map(|count| (count - 1) as f32));
        Self { volume, counts, step, first, share: 0.0 }
    }

    /// The grids of all volumes, the one that wins first. Those that don't fit are left out, and the answer says how many.
    pub fn all(volumes: &[LightProbeVolume]) -> (Vec<Self>, usize) {
        let mut sorted = volumes.to_vec();
        sorted.sort_by(|a, b| {
            let size = |v: &LightProbeVolume| v.half_extent.element_product();
            b.priority.cmp(&a.priority).then(size(a).total_cmp(&size(b))).then(a.entity.cmp(&b.entity))
        });
        let (mut grids, mut first) = (Vec::new(), 0u32);
        for volume in sorted {
            let grid = Self::new(volume, first);
            let count = grid.counts.iter().map(|c| u64::from(*c)).product::<u64>();
            if grids.len() < MOST_VOLUMES && u64::from(first) + count <= u64::from(MOST_PROBES) {
                first += count as u32;
                grids.push(grid);
            }
        }
        let left_out = volumes.len() - grids.len();
        (grids, left_out)
    }

    pub fn len(&self) -> u32 {
        self.counts.iter().product()
    }

    /// From numbers of probes to places in the world.
    pub fn to_world(&self) -> Mat4 {
        let LightProbeVolume { position, rotation, half_extent, .. } = self.volume;
        Mat4::from_rotation_translation(rotation, position) * Mat4::from_translation(-half_extent) * Mat4::from_scale(self.step)
    }

    /// The number of a probe along each axis.
    pub fn cell(&self, index: u32) -> [u32; 3] {
        let at = index - self.first;
        let [x, y, _] = self.counts;
        [at % x, at / x % y, at / (x * y)]
    }

    /// The probe at a place of a way through the grid on which each one stands beside the last.
    pub fn beside(&self, step: u32) -> u32 {
        let [mut x, mut y, z] = self.cell(step);
        let [columns, rows, _] = self.counts;
        if (y + z * rows) % 2 == 1 {
            x = columns - 1 - x;
        }
        if z % 2 == 1 {
            y = rows - 1 - y;
        }
        self.first + x + columns * (y + rows * z)
    }

    /// The probes beside one, up to six.
    pub fn around(&self, index: u32) -> impl Iterator<Item = u32> + use<> {
        let (cell, counts) = (self.cell(index), self.counts);
        [1, counts[0], counts[0] * counts[1]].into_iter().enumerate().flat_map(move |(axis, step)| {
            let before = (cell[axis] > 0).then(|| index - step);
            before.into_iter().chain((cell[axis] + 1 < counts[axis]).then(|| index + step))
        })
    }

    /// The probes up to `far` of them away along each axis.
    pub fn near(&self, index: u32, far: u32) -> impl Iterator<Item = u32> + use<> {
        let ([x, y, z], first, [columns, rows, _]) = (self.cell(index), self.first, self.counts);
        let [across, up, along] =
            [0, 1, 2].map(|axis| [x, y, z][axis].saturating_sub(far)..([x, y, z][axis] + far + 1).min(self.counts[axis]));
        along.flat_map(move |z| {
            let across = across.clone();
            up.clone().flat_map(move |y| across.clone().map(move |x| first + x + columns * (y + rows * z)))
        })
    }

    /// Whether a place is in the volume, where its light counts in full.
    pub fn holds(&self, place: Vec3) -> bool {
        let to = self.volume.rotation.inverse() * (place - self.volume.position);
        to.abs().cmple(self.volume.half_extent - self.volume.blend).all()
    }

    /// The probe that is nearest to a place, for a place in the volume.
    pub fn nearest(&self, place: Vec3) -> Option<u32> {
        let at = self.to_world().inverse().transform_point3(place).round();
        let last = Vec3::from(self.counts.map(|count| (count - 1) as f32));
        let [x, y, z] = (at.cmpge(Vec3::ZERO).all() && at.cmple(last).all()).then(|| at.to_array().map(|v| v as u32))?;
        Some(self.first + x + self.counts[0] * (y + self.counts[1] * z))
    }

    pub fn home(&self, index: u32) -> Vec3 {
        self.to_world().transform_point3(Vec3::from(self.cell(index).map(|c| c as f32)))
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    fn volume(size: Vec3, spacing: f32) -> LightProbeVolume {
        LightProbeVolume {
            entity: 0,
            position: Vec3::new(3.0, 1.0, -2.0),
            rotation: Quat::from_rotation_y(0.4),
            half_extent: size * 0.5,
            spacing,
            blend: 0.5,
            priority: 0,
        }
    }

    #[test]
    fn a_grid_fills_its_box_from_corner_to_corner() {
        let grid = Grid::new(volume(Vec3::new(10.0, 2.6, 0.2), 1.0), 100);
        assert_eq!(grid.counts, [11, 4, 2]);
        assert_eq!(grid.len(), 88);
        let v = grid.volume;
        let corner = |sign: f32| v.position + v.rotation * (v.half_extent * sign);
        assert!((grid.home(100) - corner(-1.0)).length() < 1e-5);
        assert!((grid.home(187) - corner(1.0)).length() < 1e-5);
        assert_eq!(grid.cell(100 + 11 * 4 + 11 * 2 + 5), [5, 2, 1]);
        assert!((grid.home(101) - grid.home(100)).length() - 1.0 < 1e-5);
    }

    #[test]
    fn a_probe_knows_those_beside_it() {
        let grid = Grid::new(volume(Vec3::new(3.0, 2.0, 4.0), 1.0), 9);
        for index in 9..9 + grid.len() {
            let mut beside: Vec<_> = grid.around(index).collect();
            beside.sort_unstable();
            let near = |other: &u32| *other != index && grid.home(*other).distance(grid.home(index)) < 1.1;
            assert_eq!(beside, (9..9 + grid.len()).filter(near).collect::<Vec<_>>());
            assert_eq!(grid.nearest(grid.home(index) + Vec3::splat(0.2)), Some(index));
        }
        assert_eq!(grid.nearest(Vec3::splat(50.0)), None);
        for index in 9..9 + grid.len() {
            let near = |other: &u32| (0..3).all(|axis| grid.cell(*other)[axis].abs_diff(grid.cell(index)[axis]) <= 2);
            assert_eq!(grid.near(index, 2).collect::<Vec<_>>(), (9..9 + grid.len()).filter(near).collect::<Vec<_>>());
        }
        assert!(grid.holds(grid.volume.position) && !grid.holds(grid.home(9)));
    }

    #[test]
    fn the_way_through_a_grid_goes_from_neighbour_to_neighbour() {
        for size in [Vec3::new(3.0, 2.0, 4.0), Vec3::new(4.0, 3.0, 3.0), Vec3::new(4.0, 1.0, 2.0)] {
            let grid = Grid::new(volume(size, 1.0), 7);
            let mut way: Vec<u32> = (7..7 + grid.len()).map(|step| grid.beside(step)).collect();
            for pair in way.windows(2) {
                assert!((grid.home(pair[0]) - grid.home(pair[1])).length() < 1.001, "{pair:?}");
            }
            way.sort();
            assert!(way.into_iter().eq(7..7 + grid.len()), "each of them once");
        }
    }

    #[test]
    fn where_light_jumps_there_is_a_box() {
        let grid = Grid::new(volume(Vec3::new(20.0, 6.0, 20.0), 1.0), 0);
        let mut jumps = Jumps::default();
        let held = |jumps: &Jumps, place: Vec3| jumps.0.iter().any(|[low, high]| place.cmpge(*low).all() && place.cmple(*high).all());
        jumps.add(&grid, 500);
        jumps.add(&grid, 500);
        assert_eq!(jumps.0.len(), 1);
        for beside in grid.near(500, 1) {
            assert!(held(&jumps, grid.home(beside)), "{beside}");
        }
        assert!(grid.near(500, 3).any(|far| !held(&jumps, grid.home(far))));
        // Two crowds far from each other.
        let crowds: Vec<u32> = grid.near(0, 3).chain(grid.near(grid.len() - 1, 3)).collect();
        jumps.clear();
        crowds.iter().for_each(|index| jumps.add(&grid, *index));
        assert!(jumps.0.len() <= MOST_JUMPS);
        assert!(crowds.iter().all(|index| held(&jumps, grid.home(*index))));
        assert!(!held(&jumps, grid.volume.position), "nothing between them has jumped");
    }

    #[test]
    fn volumes_that_do_not_fit_are_left_out() {
        let large = LightProbeVolume { entity: 1, priority: 5, ..volume(Vec3::splat(40.0), 1.0) };
        let small = LightProbeVolume { entity: 2, ..volume(Vec3::splat(4.0), 1.0) };
        let (grids, left_out) = Grid::all(&[small, large, small]);
        // 41 probes a side are too many, whatever their priority.
        assert_eq!((grids.len(), left_out), (2, 1));
        assert_eq!((grids[0].first, grids[1].first), (0, 125));
        let (grids, _) = Grid::all(&[small, LightProbeVolume { priority: 5, ..small }]);
        assert_eq!(grids[0].volume.priority, 5);
    }
}
