//! What a picture looks like while the sun, some lamps or some things move. Shadows are drawn little by little then, so this
//! compares with the picture of the same moment after everything has come to rest.

use glam::{Quat, Vec3};
use horizon::render3d::nanite::gpu::INSTANCE_VISIBLE;

use crate::scene::{Light, Shot};
use crate::stage::Stage;
use crate::still::view_of;
use crate::{Options, Outcome, save};

/// Frames between two pictures, how many pictures, and the frames until all is at rest, the antialiasing too.
const EVERY: usize = 30;
const PICTURES: usize = 4;
const REST: usize = 200;
/// Things that move, no farther from the camera than this and no larger.
const THINGS: usize = 10;
const NEAR: f32 = 8.0;
/// Lamps that move, no farther away than the things.
const LAMPS: usize = 4;
/// Metres a frame.
const STEP: f32 = 0.004;

pub fn shifting(
    stage: &mut Stage,
    name: &str,
    shot: &Shot,
    light: &Light,
    options: &Options,
    what: &str,
) -> Outcome<()> {
    let view = view_of(stage, shot, light, options);
    let eye = view.camera.position;
    let ahead = view.camera.rotation * Vec3::NEG_Z;
    // Plants in the wind would not be where they were by the time all else is at rest.
    let wind = std::mem::replace(&mut stage.world.wind.strength, 0.0);
    stage.look(view.clone(), light);
    stage.settle()?;
    stage.look(view, light);
    stage.like_a_window(Some(options.parts));
    for _ in 0..REST {
        stage.shown()?;
    }
    let place = |world: &[[f32; 4]; 3]| Vec3::from([0, 1, 2].map(|row| world[row][3]));
    let mut things: Vec<(f32, usize)> = vec![];
    if matches!(what, "things" | "both") {
        for (number, instance) in stage.world.instances.iter().enumerate() {
            let way = place(&instance.world) - eye;
            if instance.flags & INSTANCE_VISIBLE != 0 && way.length() < NEAR && way.dot(ahead) > 0.7 * way.length() {
                things.push((way.length(), number));
            }
        }
        things.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Spread over the distance, so that not all of them stand on one table.
        let step = things.len().div_ceil(THINGS).max(1);
        things = things.into_iter().step_by(step).collect();
    }
    let things: Vec<usize> = things.into_iter().map(|(_, number)| number).collect();
    let names: Vec<&str> = things.iter().map(|number| stage.name_of(*number as u32)).collect();
    let lamps = if what == "lamps" { stage.lamps_near(eye + ahead * NEAR * 0.5, NEAR, LAMPS) } else { vec![] };
    let turn = if matches!(what, "sun" | "both") { options.pace.to_radians() } else { 0.0 };
    println!(
        "{name}, moving {what}: {} things {names:?}, lamps {lamps:?}, sun {} degrees a frame",
        things.len(),
        turn.to_degrees()
    );
    let mut tables = vec![];
    for picture in 0..PICTURES {
        let mut last = vec![];
        for frame in 0..EVERY {
            // To and fro, so that nothing leaves its place for good.
            let side = if (picture * EVERY + frame) / 45 % 2 == 0 { STEP } else { -STEP };
            stage.shift(&things, Vec3::new(side, 0.0, side * 0.5));
            stage.shift_lamps(&lamps, Vec3::new(side, 0.0, side * 0.5));
            let sun = Vec3::from(stage.world.environment.sun_direction);
            stage.world.environment.sun_direction = (Quat::from_rotation_y(turn) * sun).normalize().to_array();
            last = stage.shown()?;
            tables.push(stage.shadow_table_print()?);
        }
        save(&options.pictures.join(format!("{name}_{what}_{picture}_moving.png")), options.size, &last)?;
        let mut rest = vec![];
        // They stand still for a frame, and from then on nothing says that they move.
        for frame in 0..REST {
            stage.shift(if frame == 0 { &things } else { &[] }, Vec3::ZERO);
            rest = stage.shown()?;
        }
        save(&options.pictures.join(format!("{name}_{what}_{picture}_rest.png")), options.size, &rest)?;
        let off = |(a, b): (&[u8; 4], &[u8; 4])| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
        let offs: Vec<u8> = last.iter().zip(&rest).map(off).collect();
        let share = |least: u8| offs.iter().filter(|off| **off >= least).count() as f64 * 100.0 / offs.len() as f64;
        println!(
            "  picture {picture}: {:.3} % of pixels are off by 8 or more, {:.3} % by 32 or more",
            share(8),
            share(32)
        );
        let marks: Vec<[u8; 4]> =
            offs.iter().map(|off| [off.saturating_mul(4), off.saturating_mul(4), 0, 255]).collect();
        save(&options.pictures.join(format!("{name}_{what}_{picture}_off.png")), options.size, &marks)?;
    }
    tables.dedup();
    println!("  the page table changed {} times in {} frames", tables.len() - 1, PICTURES * EVERY);
    stage.like_a_window(None);
    stage.world.wind.strength = wind;
    Ok(())
}
