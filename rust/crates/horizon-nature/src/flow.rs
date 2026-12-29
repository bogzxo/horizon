//! How fast a river runs from bank to bank. What pushes a boat, what carries foam and what one sees flow are all this one field.
//!
//! It is worked out once for the way of a river, from its beginning to its end. Water goes on as it did before for a while, so the
//! fast part reaches the outer bank only after a bend has begun, and shoots on as a jet where the banks step back. As much water
//! goes through each cut, whatever its shape.

use glam::Vec2;

/// Lanes from the left bank to the right one, all as wide as each other.
pub const LANES: usize = 16;

/// How fast the water of each lane goes in its middle, along the river and to its right, as shares of the speed of the cut.
pub type Lanes = [[f32; 2]; LANES];

/// What decides how the water is shared out.
#[derive(Clone, Copy, Debug)]
pub struct Section {
    /// Metres from the beginning.
    pub gone: f32,
    /// Metres from the middle to a side, and the share of them that is under water.
    pub half: f32,
    pub wet: f32,
    /// Where it flows, 1 long.
    pub along: Vec2,
}

/// Half widths of a river over which its water takes on the shape of a new cut.
const SETTLES: f32 = 2.0;
/// How far a bend moves the fast water to its outer side, for a turn by 1 over the width of the river.
const LEANS: f32 = 1.4;
const MOST_LEAN: f32 = 0.85;
/// Metres to the side on each along from which on the water lets go of a bank that steps back, and how fast it comes back there.
const LETS_GO: f32 = 0.12;
const COMES_BACK: f32 = 0.5;
/// Half widths of a river after which a third of that is left.
const FINDS_BACK: f32 = 1.5;
/// The water that goes through a cut, as a share of what would if it were as fast as in the middle everywhere.
const FULL: f32 = 2.0 / 3.0;

fn smooth(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// Where the middle of a lane lies, from -1 at the left bank to 1 at the right one.
pub fn across_at(lane: usize) -> f32 {
    (lane as f32 + 0.5) * (2.0 / LANES as f32) - 1.0
}

/// What the lanes have at a place between them. At the banks the water stands.
pub fn between_lanes(lanes: &Lanes, across: f32) -> [f32; 2] {
    if across.is_nan() || across.abs() >= 1.0 {
        return [0.0; 2];
    }
    let at = (across + 1.0) * 0.5 * LANES as f32 - 0.5;
    let (left, part) = (at.floor(), at - at.floor());
    let left = left as i32;
    // Half a lane from the bank there is no neighbour, and the bank is that near.
    if left < 0 {
        return lanes[0].map(|share| share * (part - 0.5).max(0.0) * 2.0);
    }
    if left as usize + 1 >= LANES {
        return lanes[LANES - 1].map(|share| share * (0.5 - part).max(0.0) * 2.0);
    }
    let [a, b] = [lanes[left as usize], lanes[left as usize + 1]];
    [0, 1].map(|axis| a[axis] + (b[axis] - a[axis]) * part)
}

/// How much the river turns to its right around a cut, as the sine over its width.
fn turn(river: &[Section], number: usize) -> f32 {
    let heading = |at: f32| {
        let next = river.partition_point(|cut| cut.gone < at).clamp(1, river.len() - 1);
        let (a, b) = (&river[next - 1], &river[next]);
        let part = ((at - a.gone) / (b.gone - a.gone).max(1.0e-3)).clamp(0.0, 1.0);
        a.along.lerp(b.along, part).normalize_or_zero()
    };
    let cut = &river[number];
    heading(cut.gone - cut.half).perp_dot(heading(cut.gone + cut.half))
}

/// The lanes of each cut of a river.
pub fn lanes(river: &[Section]) -> Vec<Lanes> {
    if river.len() < 2 {
        return river.iter().map(|_| [[0.0; 2]; LANES]).collect();
    }
    let mut found: Vec<Lanes> = Vec::with_capacity(river.len());
    // How far the water has let go of its banks. It finds back to them within a few widths and not at the next cut.
    let mut free = 0.0_f32;
    for (number, cut) in river.iter().enumerate() {
        let wet = cut.wet.clamp(0.05, 1.0);
        let lean = (LEANS * turn(river, number)).clamp(-MOST_LEAN, MOST_LEAN);
        let before = number.checked_sub(1).map(|before| (&river[before], &found[before]));
        let steps_back = before.map_or(0.0, |(last, _)| {
            (cut.half * wet - last.half * last.wet.clamp(0.05, 1.0)) / (cut.gone - last.gone).max(0.05)
        });
        let back = before.map_or(0.0, |(last, _)| libm::expf(-(cut.gone - last.gone).max(0.0) / (FINDS_BACK * cut.half).max(0.1)));
        free = (free * back).max(smooth((steps_back - LETS_GO) / 0.3));
        let lets_go = COMES_BACK * free;
        // What it would be if the river went on like this.
        let mut now: [f32; LANES] = std::array::from_fn(|lane| {
            let across = across_at(lane) / wet;
            if across.abs() >= 1.0 {
                return 0.0;
            }
            (1.0 - across * across) * (1.0 - lean * across) - lets_go * smooth((across.abs() - 0.5) / 0.3)
        });
        if let Some((last, lanes)) = before {
            let keeps = libm::expf(-(cut.gone - last.gone).max(0.0) / (SETTLES * cut.half).max(0.1));
            let wider = cut.half / last.half.max(1.0e-3);
            for (lane, share) in now.iter_mut().enumerate() {
                if across_at(lane).abs() < wet {
                    *share += (between_lanes(lanes, across_at(lane) * wider)[0] - *share) * keeps;
                }
            }
        }
        let sum: f32 = now.iter().sum::<f32>() / LANES as f32;
        let even = FULL * wet / sum.max(0.15 * wet);
        found.push(now.map(|share| [share * even, 0.0]));
    }
    // What one lane loses on the way its neighbour gets, and so the water goes to the side.
    for number in 0..river.len() {
        let [from, to] = [number.saturating_sub(1), (number + 1).min(river.len() - 1)];
        let long = (river[to].gone - river[from].gone).max(0.05);
        let widens = (river[to].half - river[from].half) / long;
        let sums = [from, to].map(|at| found[at].iter().map(|lane| lane[0]).sum::<f32>().max(1.0e-3));
        let whole = found[number].iter().map(|lane| lane[0]).sum::<f32>() * (2.0 / LANES as f32);
        let mut left = 0.0;
        for lane in 0..LANES {
            let gets = found[to][lane][0] / sums[1] - found[from][lane][0] / sums[0];
            let share = found[number][lane][0];
            let aside = share * across_at(lane) * widens - (left + 0.5 * gets) / long * river[number].half * whole;
            left += gets;
            found[number][lane][1] = if share == 0.0 { 0.0 } else { aside.clamp(-1.0, 1.0) };
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn river(cuts: usize, half: impl Fn(f32) -> f32, heading: impl Fn(f32) -> f32) -> Vec<Section> {
        let cut = |number: usize| {
            let gone = number as f32;
            Section { gone, half: half(gone), wet: 1.0, along: Vec2::from_angle(heading(gone)) }
        };
        (0..cuts).map(cut).collect()
    }

    #[test]
    fn a_straight_river_is_fastest_in_the_middle_and_stands_at_its_banks() {
        let all = lanes(&river(40, |_| 3.0, |_| 0.4));
        for lanes in &all {
            assert!((between_lanes(lanes, 0.0)[0] - 1.0).abs() < 0.01 && between_lanes(lanes, 1.0) == [0.0; 2]);
            assert!((between_lanes(lanes, 0.5)[0] - 0.75).abs() < 0.01 && lanes.iter().all(|lane| lane[1].abs() < 1.0e-3));
        }
    }

    #[test]
    fn as_much_water_goes_through_each_cut() {
        let bends = river(120, |gone| 4.0 + 2.0 * (gone * 0.11).sin(), |gone| (gone * 0.07).sin());
        for lanes in lanes(&bends) {
            let mean = lanes.iter().map(|lane| lane[0]).sum::<f32>() / LANES as f32;
            assert!((mean - FULL).abs() < 1.0e-3, "{mean}");
        }
    }

    #[test]
    fn a_bend_sends_the_fast_water_to_its_outer_bank_and_a_little_late() {
        // To the right, towards +z.
        let all = lanes(&river(60, |_| 3.0, |gone| ((gone - 20.0) * 0.12).clamp(0.0, 1.6)));
        let fastest = |lanes: &Lanes| (0..LANES).max_by(|a, b| lanes[*a][0].total_cmp(&lanes[*b][0])).map(across_at).unwrap();
        assert!(fastest(&all[10]).abs() < 0.1);
        let most = |number: usize| -fastest(&all[number]);
        assert!(most(30) > 0.15 && most(30) > most(21), "{} {}", most(21), most(30));
        // On its way there the water goes to the left.
        assert!(all[22][LANES / 2][1] < -0.001, "{:?}", all[22][LANES / 2]);
    }

    #[test]
    fn water_shoots_on_where_the_banks_step_back_and_returns_beside_that() {
        let all = lanes(&river(60, |gone| if gone < 20.0 { 2.0 } else { 6.0 }, |_| 0.0));
        let after = &all[22];
        assert!(between_lanes(after, 0.0)[0] > 1.5, "{after:?}");
        assert!(between_lanes(after, 0.85)[0] < 0.0 && between_lanes(after, -0.85)[0] < 0.0, "{after:?}");
        assert!((between_lanes(&all[58], 0.0)[0] - 1.0).abs() < 0.1, "{:?}", all[58]);
    }

    #[test]
    fn what_lies_dry_beside_the_water_does_not_flow() {
        let mut bed = river(10, |_| 10.0, |_| 0.0);
        bed.iter_mut().for_each(|cut| cut.wet = 0.5);
        for lanes in lanes(&bed) {
            assert!(lanes[..4].iter().chain(&lanes[12..]).all(|lane| *lane == [0.0; 2]) && lanes[8][0] > 0.9, "{lanes:?}");
        }
    }
}
