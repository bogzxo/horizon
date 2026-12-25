//! What the frames of a walk cost while the sun, some things or some lamps move, as a player gets them: drawn as in a window,
//! with the limits on how much is drawn into shadow maps in a frame, and nothing waits for anything.

use glam::{Mat4, Quat, Vec3, Vec4};
use horizon::render3d::View3D;
use horizon::render3d::nanite::gpu::INSTANCE_VISIBLE;

use crate::scene::{Light, Show, view};
use crate::stage::{Stage, is_piece};
use crate::turns::Turn;
use crate::walk::Way;
use crate::{Options, Outcome};

/// Things are looked for from so many places on the way, so many at each, no farther away than this and with a radius
/// between these. All are in metres.
const PLACES: usize = 21;
const EACH: usize = 3;
const NEAR: f32 = 8.0;
const RADIUS: [f32; 2] = [0.05, 1.0];
/// Lamps that move, the nearest ones to the middle of the way.
const LAMPS: usize = 8;
/// Metres a frame, and the frames until they turn back.
const STEP: f32 = 0.004;
const TURN: u32 = 45;
/// The first frames raise the GPU's clock, and the numbers of a pass are some frames old.
const FIRST: usize = 30;

/// Goes the walk twice in the same way, once for the frames and once for the passes, because timestamps cost a little. The answer
/// is the mean of all frames, since much of the work is in few of them.
pub fn busy(stage: &mut Stage, show: &Show, light: &Light, options: &Options, what: &str) -> Outcome<Turn> {
    let walk = show.walk.as_ref().ok_or("the show has no walk")?;
    let way = walk.way();
    let eye = |step: u32| way.eye(step as f32 / walk.steps.max(1) as f32).ok_or("the walk goes nowhere");
    let look = |step: u32| -> Outcome<View3D> {
        let eye = eye(step)?;
        let mut view = view(eye.at, eye.to, walk.fov, options.size);
        let (parts, settings) = (options.parts, &mut view.settings);
        (settings.taa, settings.taa_memory) = (parts.taa, parts.memory);
        settings.occlusion_culling = parts.occlusion;
        (settings.bloom, settings.gtao, settings.reflections) = (parts.bloom, parts.gtao, parts.reflections);
        settings.white_temperature = light.white;
        Ok(view)
    };
    let sun = if matches!(what, "sun" | "both") { options.pace.to_radians() } else { 0.0 };
    stage.look(look(0)?, light);
    let things = if matches!(what, "things" | "both") { things(stage, &way) } else { vec![] };
    let middle = eye(walk.steps / 2)?.at;
    let lamps = if what == "lamps" { stage.lamps_near(middle, f32::MAX, LAMPS) } else { vec![] };
    let mut names: Vec<&str> = things.iter().map(|number| stage.name_of(*number as u32)).collect();
    names.sort_unstable();
    names.dedup();
    println!(
        "walk_{}, moving {what}: {} things of {} kinds, {} lamps, sun {} degrees a frame",
        light.name,
        things.len(),
        names.len(),
        lamps.len(),
        sun.to_degrees()
    );
    println!("  {names:?}");
    let start: Vec<_> = things.iter().map(|number| stage.world.instances[*number]).collect();

    let mut frames: Vec<Frame> = vec![];
    let mut passes: Vec<(&'static str, Vec<f32>)> = vec![];
    let mut counts = vec![];
    let mut stopped = 0;
    for timed in [false, true] {
        for (number, instance) in things.iter().zip(&start) {
            stage.world.instances[*number] = *instance;
        }
        stage.world.moved.clear();
        stage.like_a_window(None);
        stage.world.wind.time = 0.0;
        stage.look(look(0)?, light);
        stage.settle()?;
        stage.like_a_window(Some(options.parts));
        stage.time_steps(timed);
        for step in 0..=walk.steps {
            // This gives the sun its first place back.
            stage.go(look(step)?, light);
            turn_sun(stage, sun * step as f32);
            // To and fro, so that nothing leaves its place for good.
            let side = if step / TURN % 2 == 0 { STEP } else { -STEP };
            if !things.is_empty() {
                stage.shift(&things, Vec3::new(side, 0.0, side * 0.5));
            }
            stage.shift_lamps(&lamps, Vec3::new(side, 0.0, side * 0.5));
            let [ms, processor, ..] = stage.frame_parts()?;
            if timed {
                for (_, times) in &mut passes {
                    times.push(0.0);
                }
                for &(pass, ms) in stage.pass_times() {
                    let at = passes.iter().position(|(name, _)| *name == pass).unwrap_or_else(|| {
                        passes.push((pass, vec![0.0; step as usize + 1]));
                        passes.len() - 1
                    });
                    passes[at].1[step as usize] += ms;
                }
            } else {
                counts.push(stage.culled());
                let drawn = stage.drawn()?;
                let at = eye(step)?.at;
                let near = things.iter().filter(|number| place(stage, **number).0.distance(at) < NEAR).count();
                frames.push(Frame {
                    ms,
                    processor,
                    waiting: stage.shadows_waiting(),
                    near,
                    missing: drawn.missing,
                    overflow: drawn.overflow,
                });
            }
        }
        if !timed {
            // Everything stops where it is, and the camera with it.
            stage.go(look(walk.steps)?, light);
            turn_sun(stage, sun * walk.steps as f32);
            while stopped < 1000 {
                if !things.is_empty() {
                    stage.shift(if stopped == 0 { &things } else { &[] }, Vec3::ZERO);
                }
                stage.frame_ms()?;
                stopped += 1;
                if !stage.shadows_waiting() {
                    break;
                }
            }
        }
    }
    stage.time_steps(false);
    stage.like_a_window(None);

    let mut lines = String::from("step,ms,shadows_waiting,things_near,pages_missing,overflow");
    passes.iter().for_each(|(name, _)| lines += &format!(",{name}"));
    counts[0].iter().for_each(|(name, _)| lines += &format!(",{name}"));
    for (step, frame) in frames.iter().enumerate() {
        let Frame { ms, waiting, near, missing, overflow, .. } = frame;
        lines += &format!("\n{step},{ms:.3},{},{near},{missing},{overflow}", u32::from(*waiting));
        passes.iter().for_each(|(_, times)| lines += &format!(",{:.4}", times[step]));
        counts[step].iter().for_each(|(_, count)| lines += &format!(",{count}"));
    }
    let ending = stage.name.to_lowercase();
    std::fs::write(options.pictures.join(format!("busy_{}_{what}_{ending}.csv", light.name)), lines + "\n")?;

    println!(
        "  {:.1} m in {} steps. In ms: the middle one, the one that 1 % are slower than, the slowest",
        way.length(),
        walk.steps
    );
    let tell = |name: &str, times: &[f64]| {
        let mut sorted = times.get(FIRST..).unwrap_or(times).to_vec();
        sorted.sort_by(f64::total_cmp);
        let at = |share: usize| sorted[(sorted.len() - 1) * share / 100];
        println!("time {name}: {:.3} {:.3} {:.3}", at(50), at(99), at(100));
    };
    let whole: Vec<f64> = frames.iter().map(|frame| frame.ms).collect();
    tell("whole frame", &whole);
    let sum = |step: usize| passes.iter().map(|(_, times)| f64::from(times[step])).sum();
    tell("all passes on the GPU", &(0..frames.len()).map(sum).collect::<Vec<f64>>());
    for (name, times) in &passes {
        tell(name, &times.iter().copied().map(f64::from).collect::<Vec<f64>>());
    }
    println!("  Counted by the culling, some frames later than drawn. The middle one, the one that 5 % are above, the most");
    for number in 0..counts[0].len() {
        let mut sorted: Vec<u32> = counts.iter().skip(FIRST).map(|counts| counts[number].1).collect();
        sorted.sort_unstable();
        let at = |share: usize| sorted.get(sorted.len().saturating_sub(1) * share / 100).copied().unwrap_or(0);
        println!("count {}: {} {} {}", counts[0][number].0, at(50), at(95), at(100));
    }
    let slowest = (FIRST.min(whole.len() - 1)..whole.len()).max_by(|a, b| whole[*a].total_cmp(&whole[*b])).unwrap_or(0);
    let count = |is: fn(&Frame) -> bool| frames.iter().filter(|frame| is(frame)).count();
    let longest = frames.split(|frame| !frame.waiting).map(<[_]>::len).max().unwrap_or(0);
    println!(
        "  the slowest was step {slowest}. {:.1} moving things within {NEAR} m in the mean, pages of geometry missing in {} steps, a list full in {}",
        frames.iter().map(|frame| frame.near).sum::<usize>() as f64 / frames.len() as f64,
        count(|frame| frame.missing > 0),
        count(|frame| frame.overflow != 0),
    );
    println!(
        "  shadows could still get finer or appear in {} of {} steps, at most {longest} in a row, and for {stopped} frames after all had stopped",
        count(|frame| frame.waiting),
        frames.len(),
    );
    let mean = |times: &mut dyn Iterator<Item = f64>| times.skip(FIRST).sum::<f64>() as f32 / (frames.len() - FIRST) as f32;
    let steps: Vec<_> = passes.iter().map(|(name, times)| (*name, mean(&mut times.iter().copied().map(f64::from)))).collect();
    Ok(Turn {
        frame: Some(mean(&mut frames.iter().map(|frame| frame.ms))),
        in_a_row: None,
        card: steps.iter().filter(|(name, _)| !is_piece(name)).map(|(_, ms)| ms).sum(),
        processor: mean(&mut frames.iter().map(|frame| frame.processor)),
        steps,
    })
}

struct Frame {
    ms: f64,
    processor: f64,
    waiting: bool,
    near: usize,
    missing: u32,
    overflow: u32,
}

fn turn_sun(stage: &mut Stage, angle: f32) {
    let sun = Vec3::from(stage.world.environment.sun_direction);
    stage.world.environment.sun_direction = (Quat::from_rotation_y(angle) * sun).to_array();
}

/// The middle of a thing and its radius.
fn place(stage: &Stage, number: usize) -> (Vec3, f32) {
    let instance = &stage.world.instances[number];
    let (middle, radius) = stage.bounds_of(instance.mesh);
    let [x, y, z] = instance.world.map(Vec4::from);
    let out = Mat4::from_cols(x, y, z, Vec4::W).transpose();
    (out.transform_point3(middle), radius * instance.max_scale)
}

/// The same ones each time: what somebody on the way sees in front of them, spread over the distance.
fn things(stage: &Stage, way: &Way) -> Vec<usize> {
    let mut found: Vec<usize> = vec![];
    for at in 0..PLACES {
        let Some(eye) = way.eye(at as f32 / (PLACES - 1) as f32) else { continue };
        let ahead = (eye.to - eye.at).normalize_or_zero();
        let mut seen: Vec<(f32, usize)> = vec![];
        for (number, instance) in stage.world.instances.iter().enumerate() {
            let (middle, radius) = place(stage, number);
            let way = middle - eye.at;
            let fits = radius >= RADIUS[0]
                && radius <= RADIUS[1]
                && way.length() < NEAR
                && way.dot(ahead) > 0.7 * way.length();
            if instance.flags & INSTANCE_VISIBLE != 0 && fits && !found.contains(&number) {
                seen.push((way.length(), number));
            }
        }
        seen.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.extend(seen.iter().step_by(seen.len().div_ceil(EACH).max(1)).map(|(_, number)| *number));
    }
    found
}
