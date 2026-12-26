//! What an artist makes of the picture: its colours, by [`Look3D`], and the lens it is seen through, by [`Lens3D`].
//!
//! Everything here is a plain value of one view. What is left as it is costs nothing: without a look the tone map draws as it
//! always did, and an effect at 0 has neither passes nor textures.

use std::sync::{Arc, OnceLock};

use glam::Vec3;

/// The colours of a picture. Two of them can be [mixed](Self::mix), as where one zone goes over into another.
#[derive(Clone, Debug, PartialEq)]
pub struct Look3D {
    /// What black becomes, for each channel, in display values. White stays where it is. Below 0 the darkest get black.
    pub lift: Vec3,
    /// Above 1 makes what lies between black and white brighter, and leaves both.
    pub gamma: Vec3,
    /// Times the light of each channel, before the curve. So bright spots still roll off softly.
    pub gain: Vec3,
    /// 0 is grey and 1 as it is.
    pub saturation: f32,
    /// How much further from middle grey everything gets, in stops. 1 leaves it.
    pub contrast: f32,
    /// Tables that map the finished colours, and how much of each. A place between two zones needs two.
    pub tables: [Option<TableShare>; 2],
}

impl Default for Look3D {
    fn default() -> Self {
        Self { lift: Vec3::ZERO, gamma: Vec3::ONE, gain: Vec3::ONE, saturation: 1.0, contrast: 1.0, tables: [None, None] }
    }
}

/// A table and how much of what it says counts, from 0 to 1.
#[derive(Clone, Debug)]
pub struct TableShare {
    pub table: Arc<ColorTable>,
    pub share: f32,
}
impl PartialEq for TableShare {
    /// The same table and not one with the same colours, of which a large one has half a million.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.table, &other.table) && self.share == other.share
    }
}

impl Look3D {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    /// From one look, at 0, to another, at 1. Of up to four tables the two with the largest shares stay, and they take what the
    /// others had, so that the picture is as strongly graded as before.
    pub fn mix(&self, to: &Self, share: f32) -> Self {
        let t = share.clamp(0.0, 1.0);
        if t == 0.0 {
            return self.clone();
        }
        if t == 1.0 {
            return to.clone();
        }
        let mut tables: Vec<TableShare> = vec![];
        for (look, much) in [(self, 1.0 - t), (to, t)] {
            for one in look.tables.iter().flatten().filter(|one| one.share > 0.0) {
                match tables.iter_mut().find(|other| Arc::ptr_eq(&other.table, &one.table)) {
                    Some(other) => other.share += one.share * much,
                    None => tables.push(TableShare { table: one.table.clone(), share: one.share * much }),
                }
            }
        }
        tables.sort_by(|a, b| b.share.total_cmp(&a.share));
        let all: f32 = tables.iter().map(|one| one.share).sum();
        tables.truncate(2);
        let kept: f32 = tables.iter().map(|one| one.share).sum();
        let mut tables = tables.into_iter().map(|one| TableShare { share: one.share * all / kept, ..one });
        let ratio = |a: f32, b: f32| a.max(1.0e-4).powf(1.0 - t) * b.max(1.0e-4).powf(t);
        let each = |a: Vec3, b: Vec3| Vec3::new(ratio(a.x, b.x), ratio(a.y, b.y), ratio(a.z, b.z));
        Self {
            lift: self.lift.lerp(to.lift, t),
            // The eye takes these as factors: halfway from 1 to 4 is 2.
            gamma: each(self.gamma, to.gamma),
            gain: each(self.gain, to.gain),
            saturation: self.saturation + (to.saturation - self.saturation) * t,
            contrast: self.contrast + (to.contrast - self.contrast) * t,
            tables: [tables.next(), tables.next()],
        }
    }
}

/// Between two colour temperatures, in kelvin. The eye sees the steps of 1 / temperature as even: from 2000 to 3000 K is far, and
/// from 9000 to 10,000 K hardly anything.
pub fn mix_kelvin(from: f32, to: f32, share: f32) -> f32 {
    let [a, b] = [from, to].map(|kelvin| 1.0 / kelvin.max(1.0));
    if from == to { from } else { 1.0 / (a + (b - a) * share.clamp(0.0, 1.0)) }
}

/// What stands between the world and the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Lens3D {
    /// How much darker the corners are, from 0 to 1. At 1 they keep a third of their light.
    pub vignette: f32,
    /// How far red and blue lie apart towards the edge, from 0 to 1. At 1 that is 1.2 % of the way to a corner.
    pub aberration: f32,
    /// How much dirt on the glass catches of what glows, from 0 to 1. Without bloom there is none to be seen.
    pub dirt: f32,
    /// Where the dirt lies. `None` takes [`DirtMask::usual`].
    pub dirt_mask: Option<Mask>,
    /// The f-number: 1.4 blurs much of what is out of focus and 16 hardly any. 0 is a lens without any blur.
    pub aperture: f32,
    /// Metres from the camera to what is sharp.
    pub focus_distance: f32,
    /// The blades of the diaphragm, which give points of light their shape. Below 5 it is round.
    pub blades: u32,
    /// The part of a frame for which the shutter is open, from 0 to 1. Film has 0.5.
    pub motion_blur: f32,
}

impl Default for Lens3D {
    fn default() -> Self {
        Self {
            vignette: 0.0,
            aberration: 0.0,
            dirt: 0.0,
            dirt_mask: None,
            aperture: 0.0,
            focus_distance: 10.0,
            blades: 0,
            motion_blur: 0.0,
        }
    }
}

/// Metres. The film that a focal length is meant for, that of a photo camera for 35 mm film.
pub const FILM_HEIGHT: f32 = 0.024;

/// The vertical angle of view in degrees of a lens with this focal length in millimetres.
pub fn fov_of(focal_length: f32) -> f32 {
    2.0 * (FILM_HEIGHT * 500.0 / focal_length.max(1.0)).atan().to_degrees()
}
/// The focal length in millimetres of a lens with this vertical angle of view in degrees.
pub fn focal_length_of(fov: f32) -> f32 {
    FILM_HEIGHT * 500.0 / (fov.clamp(0.1, 179.0).to_radians() * 0.5).tan()
}

/// A [`DirtMask`] that many views can share. It is equal to another only if it is the same one.
#[derive(Clone, Debug)]
pub struct Mask(pub Arc<DirtMask>);
impl PartialEq for Mask {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A picture with how dirty the lens is, row by row from the top. It is stretched over the whole view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirtMask {
    size: [u32; 2],
    shades: Vec<u8>,
}

impl DirtMask {
    /// `None` if there isn't one byte for each pixel, or a side is empty or over 4096.
    pub fn new(size: [u32; 2], shades: Vec<u8>) -> Option<Self> {
        let fits = size.iter().all(|side| (1..=4096).contains(side)) && shades.len() == size[0] as usize * size[1] as usize;
        fits.then_some(Self { size, shades })
    }
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn shades(&self) -> &[u8] {
        &self.shades
    }

    /// Dust, a few spots that dried, and the trace of a cloth. It is worked out once.
    pub fn usual() -> Mask {
        static USUAL: OnceLock<Mask> = OnceLock::new();
        USUAL.get_or_init(|| Mask(Arc::new(Self::drawn([512, 288])))).clone()
    }

    fn drawn(size: [u32; 2]) -> Self {
        let [wide, high] = size.map(|side| side as i32);
        let mut sum = vec![0.0f32; (wide * high) as usize];
        let mut state = 0x2f6e_2b1u64;
        let mut chance = || {
            // splitmix64
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
        };
        // How many, how large at least and at most in pixels, how strong, and how much of a ring each is.
        let kinds = [(420, 0.7, 2.2, 0.55, 0.0), (60, 3.0, 9.0, 0.22, 0.6), (14, 14.0, 42.0, 0.10, 0.25)];
        for (many, least, most, strong, ring) in kinds {
            for _ in 0..many {
                let (x, y) = (chance() * wide as f32, chance() * high as f32);
                let part = chance();
                let radius = least + (most - least) * part * part;
                let strong = strong * (0.4 + 0.6 * chance());
                let around = radius.ceil() as i32 + 1;
                for row in (y as i32 - around).max(0)..(y as i32 + around + 1).min(high) {
                    for column in (x as i32 - around).max(0)..(x as i32 + around + 1).min(wide) {
                        let away = (column as f32 + 0.5 - x).hypot(row as f32 + 0.5 - y) / radius;
                        let inside = (1.0 - away).clamp(0.0, 1.0);
                        let soft = (inside * (1.0 + radius * 0.25)).min(1.0);
                        // Water leaves most of what was in it at the edge.
                        let edge = 1.0 - ring + ring * away * away;
                        sum[(row * wide + column) as usize] += strong * soft * edge;
                    }
                }
            }
        }
        // A cloth went over it in arcs.
        for (at, sum) in sum.iter_mut().enumerate() {
            let (x, y) = ((at as i32 % wide) as f32 / high as f32, (at as i32 / wide) as f32 / high as f32);
            let arc = (x - 0.3).hypot(y - 2.1);
            let lines = (arc * 95.0).sin() * (arc * 41.0 + 1.3).sin();
            let where_it_went = (1.0 - ((x - 1.05).hypot(y - 0.45) / 0.8)).clamp(0.0, 1.0);
            *sum += 0.035 * where_it_went * (0.6 + 0.4 * lines);
        }
        let shades = sum.into_iter().map(|sum| ((1.0 - (-sum).exp()) * 255.0 + 0.5) as u8).collect();
        Self { size, shades }
    }
}

/// A table of colours, as a `.cube` file has it: for some display values of red, green and blue what they become.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorTable {
    size: u32,
    /// The display values of its first and its last step.
    from: Vec3,
    to: Vec3,
    /// Red goes fastest, then green.
    colors: Vec<[f32; 3]>,
}

/// Why a file is no table.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum TableError {
    #[error("line {0} isn't three numbers and no word that a .cube file has")]
    Line(usize),
    #[error("line {0}: a table has from 2 to 65 steps each way, and a line of them up to 65536")]
    Size(usize),
    #[error("line {0}: the range has to go upwards")]
    Range(usize),
    #[error("there is neither LUT_3D_SIZE nor LUT_1D_SIZE")]
    NoSize,
    #[error("a table with a line of steps before it isn't read. Save it as a 3D table alone")]
    Both,
    #[error("{found} colours where there should be {wanted}")]
    Count { found: usize, wanted: usize },
}

/// Of a table each way. 65 is what programs for grading write at most.
const LARGEST: u32 = 65;

impl ColorTable {
    pub fn size(&self) -> u32 {
        self.size
    }
    pub fn range(&self) -> [Vec3; 2] {
        [self.from, self.to]
    }
    pub fn colors(&self) -> &[[f32; 3]] {
        &self.colors
    }

    /// Changes nothing.
    pub fn plain(size: u32) -> Self {
        let size = size.clamp(2, LARGEST);
        Self::made(size, |at| at)
    }
    /// From what each display value becomes.
    pub fn made(size: u32, of: impl Fn(Vec3) -> Vec3) -> Self {
        let step = |at: u32| at as f32 / (size - 1) as f32;
        let all = (0..size.pow(3)).map(|i| Vec3::new(step(i % size), step(i / size % size), step(i / size / size)));
        Self { size, from: Vec3::ZERO, to: Vec3::ONE, colors: all.map(|at| of(at).to_array()).collect() }
    }

    /// Reads a `.cube` file, as Adobe wrote it down and DaVinci Resolve writes it. The crates for it on crates.io were a few weeks
    /// old or had next to no users on 25 December 2026, and it is one keyword or three numbers a line.
    pub fn parse(text: &str) -> Result<Self, TableError> {
        let (mut cube, mut line) = (None, None);
        let (mut from, mut to) = (Vec3::ZERO, Vec3::ONE);
        let (mut colors, mut said) = (vec![], 0);
        // Some editors put a mark in front.
        for (number, row) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let number = number + 1;
            let row = row.trim();
            if row.is_empty() || row.starts_with('#') {
                continue;
            }
            let mut words = row.split_whitespace();
            let first = words.next().unwrap_or_default();
            let numbers = |words: std::str::SplitWhitespace<'_>, count: usize| -> Result<Vec<f32>, TableError> {
                let all: Result<Vec<f32>, _> = words.map(str::parse).collect();
                all.ok().filter(|all| all.len() == count && all.iter().all(|n| n.is_finite())).ok_or(TableError::Line(number))
            };
            let steps = |words: std::str::SplitWhitespace<'_>, most: u32| {
                let one = words.collect::<Vec<_>>();
                let [one] = one[..] else { return Err(TableError::Size(number)) };
                one.parse::<u32>().ok().filter(|n| (2..=most).contains(n)).ok_or(TableError::Size(number))
            };
            match first {
                "TITLE" => {}
                "LUT_3D_SIZE" => cube = Some(steps(words, LARGEST)?),
                "LUT_1D_SIZE" => line = Some(steps(words, 65_536)?),
                "DOMAIN_MIN" => (from, said) = (Vec3::from_slice(&numbers(words, 3)?), number),
                "DOMAIN_MAX" => (to, said) = (Vec3::from_slice(&numbers(words, 3)?), number),
                "LUT_3D_INPUT_RANGE" | "LUT_1D_INPUT_RANGE" => {
                    let both = numbers(words, 2)?;
                    (from, to, said) = (Vec3::splat(both[0]), Vec3::splat(both[1]), number);
                }
                _ => {
                    let all = numbers(row.split_whitespace(), 3)?;
                    colors.push([all[0], all[1], all[2]]);
                }
            }
        }
        let (size, wanted) = match (cube, line) {
            (Some(_), Some(_)) => return Err(TableError::Both),
            (Some(size), None) => (size, size.pow(3) as usize),
            (None, Some(steps)) => (steps, steps as usize),
            (None, None) => return Err(TableError::NoSize),
        };
        if colors.len() != wanted {
            return Err(TableError::Count { found: colors.len(), wanted });
        }
        if !(to - from).cmpgt(Vec3::splat(1.0e-6)).all() {
            return Err(TableError::Range(said));
        }
        if cube.is_some() {
            return Ok(Self { size, from, to, colors });
        }
        // Each channel for itself, so a cube has all of it.
        let along = |at: f32, channel: usize| {
            let at = at * (colors.len() - 1) as f32;
            let low = (at as usize).min(colors.len() - 2);
            let part = at - low as f32;
            colors[low][channel] * (1.0 - part) + colors[low + 1][channel] * part
        };
        let cube = Self::made(LARGEST, |at| Vec3::new(along(at.x, 0), along(at.y, 1), along(at.z, 2)));
        Ok(Self { from, to, ..cube })
    }

    /// What a display value becomes. Between the steps it goes along the four corners of a tetrahedron, which keeps greys grey.
    pub fn at(&self, shown: Vec3) -> Vec3 {
        let last = (self.size - 1) as f32;
        let at = ((shown - self.from) / (self.to - self.from)).clamp(Vec3::ZERO, Vec3::ONE) * last;
        let low = at.floor().min(Vec3::splat(last - 1.0));
        let part = (at - low).to_array();
        let mut order = [0usize, 1, 2];
        order.sort_by(|a, b| part[*b].total_cmp(&part[*a]));
        let step = [1, self.size, self.size * self.size].map(|step| step as usize);
        let mut place = low.x as usize + low.y as usize * step[1] + low.z as usize * step[2];
        let color = |place: usize| Vec3::from_array(self.colors[place]);
        let mut sum = color(place) * (1.0 - part[order[0]]);
        for (i, axis) in order.into_iter().enumerate() {
            place += step[axis];
            let next = order.get(i + 1).map_or(0.0, |next| part[*next]);
            sum += color(place) * (part[axis] - next);
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "# from a program\nTITLE \"warm evening\"\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1.0 1.0 1.0\n\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 0.5\n";

    #[test]
    fn a_cube_file_is_read_with_red_first() {
        let table = ColorTable::parse(TWO).unwrap();
        assert_eq!((table.size(), table.range()), (2, [Vec3::ZERO, Vec3::ONE]));
        assert_eq!(table.at(Vec3::X), Vec3::X);
        assert_eq!(table.at(Vec3::Z), Vec3::Z);
        assert_eq!(table.at(Vec3::ONE), Vec3::new(1.0, 1.0, 0.5));
        // Grey goes from black straight to what white becomes.
        assert!(table.at(Vec3::splat(0.5)).abs_diff_eq(Vec3::new(0.5, 0.5, 0.25), 1.0e-6));
        // Windows ends its lines another way, and some editors put a mark in front.
        assert_eq!(ColorTable::parse(&format!("\u{feff}{}", TWO.replace('\n', "\r\n"))).unwrap(), table);
    }

    #[test]
    fn what_is_wrong_with_a_file_is_said_with_its_line() {
        let after = |from: &str, to: &str| ColorTable::parse(&TWO.replace(from, to)).unwrap_err();
        assert_eq!(after("LUT_3D_SIZE 2\n", ""), TableError::NoSize);
        assert_eq!(after("LUT_3D_SIZE 2", "LUT_3D_SIZE 900"), TableError::Size(3));
        assert_eq!(after("LUT_3D_SIZE 2", "LUT_3D_SIZE"), TableError::Size(3));
        assert_eq!(after("1 1 0.5", "1 1"), TableError::Line(14));
        assert_eq!(after("1 1 0.5", "1 1 NaN"), TableError::Line(14));
        assert_eq!(after("1 1 0.5\n", ""), TableError::Count { found: 7, wanted: 8 });
        assert_eq!(after("DOMAIN_MAX 1.0 1.0 1.0", "DOMAIN_MAX 1 0 1"), TableError::Range(5));
        assert_eq!(after("LUT_3D_SIZE 2", "LUT_1D_SIZE 4\nLUT_3D_SIZE 2"), TableError::Both);
        assert_eq!(after("TITLE", "TITEL"), TableError::Line(2));
    }

    #[test]
    fn a_line_of_steps_becomes_a_table() {
        let mut text = String::from("LUT_1D_SIZE 1024\nLUT_1D_INPUT_RANGE 0 1\n");
        for i in 0..1024 {
            let x = i as f32 / 1023.0;
            text += &format!("{} {} {}\n", x * x, x, 1.0 - x);
        }
        let table = ColorTable::parse(&text).unwrap();
        for x in [0.0f32, 0.1, 0.33, 0.5, 0.97, 1.0] {
            let found = table.at(Vec3::splat(x));
            assert!(found.abs_diff_eq(Vec3::new(x * x, x, 1.0 - x), 1.0e-3), "{x}: {found}");
        }
    }

    #[test]
    fn a_plain_table_changes_nothing() {
        for size in [2, 17, 33] {
            let table = ColorTable::plain(size);
            for at in [Vec3::ZERO, Vec3::new(0.2, 0.7, 0.4), Vec3::new(1.0, 0.0, 0.5), Vec3::ONE] {
                assert!(table.at(at).abs_diff_eq(at, 1.0e-6), "{size}: {at}");
            }
            // Beyond the ends it stays at them.
            assert!(table.at(Vec3::splat(3.0)).abs_diff_eq(Vec3::ONE, 1.0e-6));
        }
    }

    #[test]
    fn looks_mix_evenly_and_keep_two_tables() {
        let [a, b, c] = [2, 3, 4].map(|size| Arc::new(ColorTable::plain(size)));
        let with = |table: &Arc<ColorTable>, share| Look3D { tables: [Some(TableShare { table: table.clone(), share }), None], ..Default::default() };
        let bright = Look3D { gain: Vec3::splat(4.0), saturation: 0.0, ..with(&a, 1.0) };
        assert_eq!(bright.mix(&Look3D::default(), 0.0), bright);
        assert!(bright.mix(&Look3D::default(), 1.0).is_neutral());
        let half = Look3D::default().mix(&bright, 0.5);
        assert!((half.gain.x - 2.0).abs() < 1.0e-5 && half.saturation == 0.5 && half.tables[0].as_ref().unwrap().share == 0.5);
        // The same table on both sides stays one.
        let same = with(&a, 1.0).mix(&with(&a, 0.5), 0.5);
        assert!(same.tables[1].is_none() && same.tables[0].as_ref().unwrap().share == 0.75);
        // Of three the weakest goes, and the others make up for it.
        let three = with(&a, 1.0).mix(&with(&b, 1.0), 0.5).mix(&with(&c, 1.0), 0.1);
        let shares: Vec<f32> = three.tables.iter().flatten().map(|one| one.share).collect();
        assert!(shares.len() == 2 && (shares[0] + shares[1] - 1.0).abs() < 1.0e-5, "{shares:?}");
        assert!(three.tables.iter().flatten().all(|one| !Arc::ptr_eq(&one.table, &c)));
    }

    #[test]
    fn temperatures_mix_as_the_eye_sees_them() {
        assert_eq!(mix_kelvin(6500.0, 6500.0, 0.3), 6500.0);
        assert!((mix_kelvin(2000.0, 10_000.0, 0.5) - 3333.3).abs() < 1.0);
    }

    #[test]
    fn a_focal_length_is_an_angle_of_view() {
        // By the tables for 35 mm film.
        for (millimetres, degrees) in [(24.0, 53.1), (35.0, 37.8), (50.0, 27.0), (85.0, 16.1)] {
            assert!((fov_of(millimetres) - degrees).abs() < 0.1, "{millimetres} mm: {}", fov_of(millimetres));
            assert!((focal_length_of(fov_of(millimetres)) - millimetres).abs() < 0.01);
        }
    }

    #[test]
    fn the_usual_dirt_is_thin_and_always_the_same() {
        let mask = DirtMask::usual();
        assert_eq!(*mask.0, DirtMask::drawn(mask.0.size()));
        let mean = mask.0.shades().iter().map(|shade| f32::from(*shade)).sum::<f32>() / mask.0.shades().len() as f32 / 255.0;
        assert!((0.01..0.2).contains(&mean), "{mean}");
        assert!(mask.0.shades().iter().any(|shade| *shade > 80), "no speck can be seen");
        assert!(DirtMask::new([4, 4], vec![0; 15]).is_none() && DirtMask::new([4, 4], vec![0; 16]).is_some());
    }
}
